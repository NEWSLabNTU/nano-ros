//! Stage 4c — generate the entry package (phase-383 W3.b, RFC-0065 D4).
//!
//! **This is the headline claim of the phase**: "the entry stops being
//! hand-written". Everything else generates a *build file*; this generates the
//! program.
//!
//! ## What an entry actually is
//!
//! Measured across the tree before writing any of this: every Rust entry source
//! is **≤ 6 non-comment lines**, every *embedded* C/C++ entry has **zero**
//! source files, and a native C entry is two lines. The Rust ones look like:
//!
//! ```ignore
//! #![no_std]
//! #![no_main]
//! use panic_semihosting as _;
//! nros::main!(panic = "own", launch = "demo_bringup");
//! ```
//!
//! Three parts, and all three are derivable:
//!
//! | part | derived from |
//! | --- | --- |
//! | the `no_std` / `no_main` shell | the board's `entry_kind` |
//! | the board boilerplate (`use panic_semihosting as _;`, `esp_app_desc!()`) | the board descriptor's `entry.crate_root_extra` |
//! | `nros::main!(launch = …, args = …)` | the image |
//!
//! The second is the one worth pointing at: `crate_root_extra` already carries
//! each board's shell verbatim, so this emitter needs **no per-board knowledge
//! of its own**. Adding a board adds a descriptor, not a branch here.
//!
//! ## Why `nros::main!` and not the expanded form
//!
//! `nros codegen entry` can emit the fully expanded entry, and using it here
//! would be a mistake. The macro reads the launch XML **at expansion time**, so
//! a generated entry that calls it keeps its derivation LIVE: add a node to the
//! launch file and the next compile picks it up. Expanding here would freeze
//! the node set into a file regenerated only when the builder decides to.
//!
//! It is also what makes `nros materialize` cheap (D5): the materialised
//! package is the same six lines, and the part a user would want to keep
//! editing is the shell — not a hundred lines of expansion.
//!
//! ## Paths are relative, always
//!
//! A generated entry sits in `build/<coord>/` and depends on crates in the
//! nano-ros checkout and node packages in the user's workspace — three trees.
//! Every path between them is computed relative (W3.c); an absolute one is a
//! manifest that only builds on the machine that wrote it.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use crate::orchestration::board_descriptor::{BoardDescriptor, EntryKind};

/// Everything the emitter needs. Assembled by the caller so this module does
/// no discovery of its own and stays testable without a workspace.
#[derive(Debug, Clone)]
pub struct EntrySpec {
    /// `[image.<id>]` key — names the package (`<id>_entry`), which is how
    /// `nros::main!` finds the image again (`leaf_system::for_entry`).
    pub image_id: String,
    /// `"<bringup>:<file.launch.xml>"`, or just `"<bringup>"` for its default.
    pub launch: String,
    /// Launch arguments bound at resolve time — how an image selects a machine.
    pub args: BTreeMap<String, String>,
    /// RFC-0077 panic policy, already validated. `None` leaves the macro's own
    /// default in place.
    pub panic: Option<String>,
    /// RFC-0065 D5 amendment — `[image.<id>] before_boot`, already validated.
    pub before_boot: Option<String>,
    /// Issue 1340 — `[image.<id>] producers`: whether the host board crate
    /// gets its census and profile producers. `true` unless the image states
    /// `producers = false`. The leaf road honoured it (`facade.rs`); the
    /// generated workspace entry wrote `true` whatever the image said, so a
    /// migrated measurement image grew by the producers' state (phase-531 W7).
    pub host_producers: bool,
    /// Node packages the launch file names, as (crate name, directory).
    pub nodes: Vec<(String, PathBuf)>,
    /// RFC-0121 D9 — `[image.<id>] features`, resolved per node package
    /// (`orchestration::image::resolve_image_features`): crate name -> the
    /// features its dependency line turns on. Absent or empty for a node
    /// writes the line with none.
    pub node_features: BTreeMap<String, Vec<String>>,
    /// The nano-ros checkout, for `nros` / board / platform crate paths.
    pub nano_ros_root: PathBuf,
    /// The features and backend registration this image's declarations imply
    /// (RFC-0071 D13), stated on the entry's own dependency lines and in its
    /// own source. `None` writes an entry with neither, which only a unit test
    /// wants: the caller derives it for every image.
    pub selection: Option<crate::orchestration::facade::EntrySelection>,
    /// Dependencies the BRINGUP implies, as `name = { … }` manifest lines.
    ///
    /// A declaration in `system.toml` can make the macro emit code that needs a
    /// crate no node package brings: `[[bridge]]` makes it call
    /// `nros_bridge::run_from_config_str`, and without the dep the generated
    /// entry fails with `cannot find module or crate` several frames inside the
    /// macro. The hand-written bridge entries listed `nros-bridge` by hand;
    /// nothing else in the graph would have told the emitter.
    ///
    /// Manifest lines rather than a structured type, for the same reason as
    /// `crate_root_deps`: a dependency spec is already a small language and
    /// re-modelling it here would be a second grammar to keep in step.
    pub bringup_deps: Vec<String>,
    /// The WEST APPLICATION half, for a Zephyr staticlib entry (phase-470
    /// W5.a). `None` on every other road.
    ///
    /// Zephyr is the one driver that hands cargo no settings file: the command
    /// line belongs to zephyr-lang-rust's `rust_cargo_application()`, so the
    /// facts every other image carries in `nros-cargo.toml` have to reach
    /// cargo through this manifest instead. [`super::west_app`] derives them
    /// and explains each one.
    pub west: Option<super::west_app::WestApp>,
    /// `[image.<id>] entry_shape`, already resolved against the image's
    /// framework and its board's descriptor by
    /// `nros_orchestration_ir::image_entry_shape`. `Some("start-stop")` makes
    /// the entry a staticlib a host process links: `nros::main!` then exports
    /// `nros_app_start` / `nros_app_stop` and emits no `main`.
    // GitHub #7649.
    pub entry_shape: Option<&'static str>,
}

impl EntrySpec {
    /// The image chose the start/stop shape: the entry is a staticlib with no
    /// `main`, linked by a foreign build.
    #[must_use]
    pub fn is_start_stop(&self) -> bool {
        self.entry_shape == Some("start-stop")
    }
}

/// Issue 1419 — the host board crate, whose generated entry turns on its
/// `census` feature (the Rust census producer).
const HOST_BOARD_CRATE: &str = "nros-board-linux";

/// The host board crate's build-time producers: the entity-census recorder
/// and (phase-463 W7) the profiler, both registered only when their
/// `$NROS_CENSUS_OUT` / `$NROS_PROFILE_OUT` asks. Keyed on the CRATE, which is
/// host-only by construction, so no RTOS entry can reach it; empty when the
/// image states `producers = false` (issue 1340). The one rule for a
/// generated entry's board line and an owned entry's adapter alike.
#[must_use]
pub fn host_producer_features(board_crate: &str, host_producers: bool) -> Vec<String> {
    if board_crate == HOST_BOARD_CRATE && host_producers {
        vec!["census".to_string(), "profile".to_string()]
    } else {
        Vec::new()
    }
}

/// Board facts the emitter needs, lifted out of [`BoardDescriptor`] so callers
/// can construct one in a test without a catalog.
#[derive(Debug, Clone)]
pub struct BoardFacts {
    pub entry_kind: EntryKind,
    /// Board crate to depend on; `None` for crate-less host boards.
    pub board_crate: Option<String>,
    /// Workspace-relative path to that crate.
    pub crate_path: Option<String>,
    pub board_features: Vec<String>,
    /// `nros/<feature>` this board selects — `platform-posix`, `platform-zephyr`.
    pub platform_feature: String,
    /// Verbatim crate-root items: the panic-crate `use`, `esp_app_desc!()`.
    pub crate_root_extra: String,
    /// Manifest lines for the crates [`Self::crate_root_extra`] names. Travels
    /// WITH it — a crate-root `use` whose crate is not a dependency is a
    /// generated entry that does not compile.
    pub crate_root_deps: Vec<String>,
    /// The panic policy the board's entry takes when the image states none —
    /// [`crate::orchestration::board_descriptor::BoardEntry::panic`].
    pub default_panic: Option<String>,
    /// Crate-root items that are the board's panic handler, kept apart until
    /// [`Self::for_image_panic`] knows the image's policy —
    /// [`crate::orchestration::board_descriptor::BoardEntry::own_panic_root_extra`].
    pub own_panic_root_extra: String,
    /// Manifest lines for [`Self::own_panic_root_extra`].
    pub own_panic_root_deps: Vec<String>,
}

/// The board crate `nros::main!` will emit a reference to, if any.
///
/// **Read from `board_path_for`, NOT from the descriptor's `board_crate`, and
/// the difference is load-bearing.** Those two disagree: the `linux` descriptor
/// declares no `board_crate` ("crate-less host board"), while
/// `nros_orchestration_ir::board_path_for("linux")` returns
/// `::nros_board_linux::LinuxBoard` — which the macro emits, and which
/// therefore must be in scope or the generated entry does not compile. The
/// hand-written `linux_entry` depends on `nros-board-linux` for exactly this
/// reason, and the same holds for zephyr.
///
/// So: the macro's mapping is authoritative here, because the macro's output is
/// what has to build. Two sources for one fact is this repository's named
/// defect class; this function picks the one that is checkable by compilation.
/// Tries each key in order and takes the first that resolves. The mapping is
/// keyed on the board key (`linux`, `freertos`, `zephyr`). Callers pass the
/// image id, then its board, then its platform; an id that is not a board key
/// (`native` since phase-500 W1) simply misses and the board answers.
#[must_use]
pub fn macro_board_crate(candidates: &[&str]) -> Option<String> {
    for key in candidates {
        if key.is_empty() {
            continue;
        }
        if let Some(path) = nros_orchestration_ir::board_path_for(key) {
            return crate_of_board_type(path);
        }
    }
    None
}

/// The crate a board type path names: `::nros_board_linux::LinuxBoard` →
/// `nros-board-linux`.
fn crate_of_board_type(path: &str) -> Option<String> {
    let krate = path.trim().trim_start_matches(':').split("::").next()?;
    (!krate.is_empty()).then(|| krate.replace('_', "-"))
}

impl BoardFacts {
    /// These facts as ONE image sees them: the board's panic-handler items
    /// folded into the crate-root items when the image's effective panic
    /// policy (its own `panic`, else the board's default) is `own` or unstated,
    /// and dropped otherwise.
    ///
    /// The one place both roads ask — the generated entry
    /// ([`render_manifest`], [`render_source`]) and the selection package
    /// (`orchestration::facade`). Each used to spell the rule itself, and only
    /// one did (phase-535 W0).
    #[must_use]
    pub fn for_image_panic(&self, image_panic: Option<&str>) -> BoardFacts {
        let mut b = self.clone();
        let effective = image_panic.or(self.default_panic.as_deref());
        if effective.is_none_or(|p| p == "own") {
            if !b.own_panic_root_extra.trim().is_empty() {
                if !b.crate_root_extra.trim().is_empty() {
                    b.crate_root_extra.push('\n');
                }
                b.crate_root_extra
                    .push_str(b.own_panic_root_extra.trim_end());
            }
            b.crate_root_deps
                .extend(b.own_panic_root_deps.iter().cloned());
        }
        b.own_panic_root_extra.clear();
        b.own_panic_root_deps.clear();
        b
    }

    /// Lift from a descriptor, taking the board crate from the type the MACRO
    /// will name: the descriptor's `[board.entry] type`, else the table.
    ///
    /// `candidates` are deploy-key spellings to try, most specific first —
    /// typically `[image_id, board, platform]`.
    #[must_use]
    pub fn from_descriptor_for(d: &BoardDescriptor, candidates: &[&str]) -> Self {
        let mut f = Self::from_descriptor(d);
        // Issue 2849 -- the macro's own precedence: the descriptor's
        // `[board.entry] type` (handed to it as NROS_BOARD_TYPE) before the
        // compiled-in table. A board copied out of tree from a shipped
        // descriptor is in no table, so only its `type` can name the crate
        // the generated entry must depend on.
        let stated = d
            .entry
            .as_ref()
            .and_then(|e| e.board_type.as_deref())
            .and_then(crate_of_board_type);
        if let Some(k) = stated.or_else(|| macro_board_crate(candidates)) {
            // The descriptor's crate_path only applies to ITS crate name; a
            // different crate takes the conventional location.
            if f.board_crate.as_deref() != Some(k.as_str()) {
                f.crate_path = None;
            }
            f.board_crate = Some(k);
        }
        f
    }

    /// Lift from a descriptor alone. Prefer [`Self::from_descriptor_for`],
    /// which also resolves the crate the macro will reference.
    #[must_use]
    pub fn from_descriptor(d: &BoardDescriptor) -> Self {
        Self {
            entry_kind: d.entry_kind,
            board_crate: d.board_crate.clone(),
            crate_path: d.crate_path.clone(),
            board_features: d.board_features.clone(),
            platform_feature: d.platform_feature.clone(),
            crate_root_extra: d
                .entry
                .as_ref()
                .map(|e| e.crate_root_extra.clone())
                .unwrap_or_default(),
            crate_root_deps: d
                .entry
                .as_ref()
                .map(|e| e.crate_root_deps.clone())
                .unwrap_or_default(),
            default_panic: d.entry.as_ref().and_then(|e| e.panic.clone()),
            own_panic_root_extra: d
                .entry
                .as_ref()
                .map(|e| e.own_panic_root_extra.clone())
                .unwrap_or_default(),
            own_panic_root_deps: d
                .entry
                .as_ref()
                .map(|e| e.own_panic_root_deps.clone())
                .unwrap_or_default(),
        }
    }
}

/// Package name for an image's entry. The rule lives beside its other reader,
/// `leaf_system::for_entry`, which maps a generated entry back to its image.
#[must_use]
pub fn package_name(image_id: &str) -> String {
    nros_orchestration_ir::leaf_system::entry_package_name(image_id)
}

/// Board-crate cargo features DERIVED from the image's own resolved SCHEDULE
/// (phase-470 W5.b2, issue 1288).
///
/// ## Why derived and not declared
///
/// Exactly one entry in the tree named board-crate features by hand —
/// `examples/workspaces/realtime-rust/src/zephyr_entry`, as
/// `nros-board-zephyr = { features = ["sched_tasks", "zephyr-edf"] }`, now deleted —
/// and a generated entry had no way to say it. The declarative answer would be a new
/// `[image.<id>] board_features` key; it was REJECTED because both features are
/// functions of a fact the bringup already states, and a second statement of one
/// fact is this repository's named defect class.
///
/// They are derived from the SAME predicate their consumer keys on:
///
/// | feature | condition | the consumer's own test |
/// | --- | --- | --- |
/// | `sched_tasks` | the resolved table is not the degenerate single `default` sched task | `nros::main!`'s Zephyr arm: `let multi_sched_task = resolved_sched_tasks.filter(\|t\| !t.is_single_sched_task())`, and `Some(_)` is the arm that emits `ZephyrBoard::run_sched_tasks` — which is itself `#[cfg(feature = "sched_tasks")]` |
/// | `zephyr-edf` | some sched task is `class = "real_time"` AND carries a `deadline` | `nros_board_zephyr::entry_sched_tasks::apply_sched_task_deadline`'s body: `if sched_task.class == Some("real_time") { if let Some(us) = sched_task.deadline_us { … } }` |
///
/// The table this reads is the one `plan_from_model` + `resolve_plan_sched`
/// produce, from `model.execution.tasks` lowered for the image's own RTOS key —
/// the same `nros_orchestration_ir::resolve_sched_tasks` over the same SystemModel the
/// macro expands against. So this is not a heuristic that happens to agree: it
/// is the same computation on the same input, which is the only standard under
/// which a derivation beats a declaration.
///
/// ## The two ways it could be wrong, and what each costs
///
/// * **False negative** (the macro emits `run_sched_tasks`, this says no feature) — a
///   COMPILE error in the generated entry, naming the missing method. Loud.
/// * **False positive** (feature on, macro takes the single-sched-task arm) — a wider
///   dep graph (`sched_tasks` pulls `nros-log` + `nros-platform-cffi`) and dead code
///   the linker drops. `zephyr-edf` additionally cannot misbehave against the
///   Kconfig: `nros_zephyr_set_current_deadline` is compiled to a no-op RETURNING
///   0 without `CONFIG_SCHED_DEADLINE`, and the caller logs its marker only on a
///   1 — so a derived `zephyr-edf` on an image whose kernel lacks EDF is an
///   honest fall-through to the cooperative monitor, not a link error. (The
///   feature's own doc-comment says it "must match the image's
///   `CONFIG_SCHED_DEADLINE`"; the shim measured says otherwise, and the shim is
///   the code.)
///
/// ## The totality check, over the whole tree rather than the two migrated rows
///
/// `git ls-files '*system.toml' | xargs grep -l '^\[tiers\.'` reports SEVEN
/// bringups, not the five an earlier draft of this comment counted (it read
/// `examples/workspaces/` only and missed
/// `nros-tests/fixtures/orchestration_sched_tasks_{native,freertos}`):
/// `realtime-rust`, `realtime-c` x2 (`demo_bringup` + `smp_bringup`),
/// `realtime-cpp`, `realtime-cpp-subnode-portable`, and those two fixtures.
///
/// * **No false negative is possible.** A table is multi-sched-task only when some
///   callback group binds to a sched task other than `default`, and `resolve_sched_tasks`
///   refuses a group naming a sched task the system did not declare
///   (`SchedTaskResolveError::UnknownSchedTask`). So "wants `sched_tasks`" implies "declares
///   `[tasks.*]`", by construction rather than by survey. Of the seven, four
///   have a Zephyr image — `realtime-rust` and `realtime-c` x2 and
///   `realtime-cpp` — and `realtime-rust`'s is the only RUST one; the other
///   three keep hand-written C/C++ applications, which `generate_entry`
///   locates rather than generates, so this function never sees them. The two
///   fixtures deploy to freertos and native.
/// * **No false positive is possible either**, for the same reason in reverse:
///   the predicate here is `resolved_sched_tasks.filter(|t| !t.is_single_sched_task())`,
///   character for character what `nros::main!`'s `multi_sched_task` binding is, over
///   the same `resolve_sched_tasks` output for the same board's RTOS key
///   (`sched_task_rtos_key_for`, which both producers already share). The feature is
///   named exactly when the code it gates is emitted.
///
/// The per-RTOS half matters and is easy to get wrong: `class` is stated on
/// `[tasks.<name>]` but `deadline` on `[tasks.<name>.<rtos>]`, so `deadline_us`
/// is only visible once the plan's schedule has been resolved for THIS image's
/// RTOS key. `[board.zephyr]` and `[board."native_sim/native/64"]` are both
/// `BoardFamily::Zephyr` in `nros_entry_lower::BOARD_KEYS`, so the two
/// spellings of this board select the same `[tasks.*.zephyr]` sub-table — which
/// is what makes `realtime-rust`'s authored `board = "zephyr"` safe here.
///
/// ## `declares` is not optional
///
/// Only a feature the board crate actually DECLARES is emitted, for the reason
/// [`crate::orchestration::facade::crate_declares_feature`] gives: a missing
/// feature is a build the user can fix, a bogus one fails cargo resolution
/// outright. `sched_tasks` and `zephyr-edf` exist on `nros-board-zephyr` alone today,
/// so the guard is also what keeps this from naming them at a board that has
/// never heard of them — this function needs no board branch of its own.
#[must_use]
pub fn schedule_board_features(
    sched_tasks: Option<&nros_orchestration_ir::ResolvedSchedTaskTable>,
    declares: impl Fn(&str) -> bool,
) -> Vec<String> {
    let Some(table) = sched_tasks.filter(|t| !t.is_single_sched_task()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if declares("sched_tasks") {
        out.push("sched_tasks".to_string());
    }
    let wants_edf = table
        .sched_tasks
        .iter()
        .any(|t| t.class.as_deref() == Some("real_time") && t.deadline_us.is_some());
    if wants_edf && declares("zephyr-edf") {
        out.push("zephyr-edf".to_string());
    }
    // Issue 2017 (RFC-0108 D6) -- a multi-sched-task schedule runs the LEVEL
    // runner, and a board whose kernel is built per image (the FreeRTOS
    // family, through its build.rs) stops time-slicing for it.
    if declares("level-image") {
        out.push("level-image".to_string());
    }
    out
}

/// The words an image's deploy token and board crate are searched by, most
/// specific first: the BOARD the user declared, then the image id, then the
/// platform. ONE order for the workspace road (`cmd::build`) and the
/// single-package leaf road (`cmd::leaf_settings`).
///
/// The image id is a label that may happen to be a board token too. Taking it
/// first resolved `[image.freertos] board = "mps2-an385-freertos"` to the
/// generic `freertos` board (issue 0798), and on the leaf road, which kept
/// that order, an `[image.mps2-an385-baremetal]` that named the old RTIC board
/// word took `board-entry` instead of `rtic` once `mps2-an385-baremetal` became
/// a `BOARD_PATHS` key (phase-517 W2).
///
/// **Only the resolved board's OWN `names` count** (phase-548 W1). The image
/// id and the platform are kept in that order when the descriptor answers to
/// them, and dropped when it does not: the platform word `freertos` is the mps2
/// board's ALIAS, so for the `freertos-posix` board (`platform = "freertos"`) it
/// picked `nros-board-mps2-an385-freertos` — the lwIP/Cortex-M3 crate — for a
/// host image, and the build died far from the cause. The same fall-through
/// gave `mps3-an536-freertos` and `s32z270-freertos`, which name crates of
/// their own, the mps2 crate. The descriptor's other names follow, so a board
/// written by one alias still finds the key another alias is spelled by. When
/// none of them is a `BOARD_PATHS` key, nothing answers and the Rust emitter
/// refuses the board by name, instead of another board's crate answering.
#[must_use]
pub fn deploy_candidates<'a>(
    board: &'a str,
    image_id: &'a str,
    platform: &'a str,
    names: &'a [String],
) -> Vec<&'a str> {
    let own = |k: &str| names.iter().any(|n| n.eq_ignore_ascii_case(k));
    let mut out: Vec<&'a str> = Vec::new();
    for k in [board, image_id, platform] {
        if !k.is_empty() && own(k) && !out.contains(&k) {
            out.push(k);
        }
    }
    for n in names {
        if !out.iter().any(|k| k.eq_ignore_ascii_case(n)) {
            out.push(n.as_str());
        }
    }
    out
}

/// The board-crate feature that turns on the ENTRY surface `nros::main!`
/// drives, for the image's RESOLVED framework.
///
/// Issue 1305. `nros-board-mps2-an385` gates its `BoardEntry` impl behind
/// `board-entry` and its RTIC surface behind `rtic` — one crate, two entry
/// shapes. Which one an image needs is the image's framework as
/// `nros_orchestration_ir::image_framework` resolves it (RFC-0111 D3,
/// phase-562 W2; [`BoardDescriptor::image_framework`]), not a property of the
/// crate and not the order `deploy_candidates` searches in: that search only
/// finds the board. The descriptor's `board_features` cannot say it (it is
/// one list for every image of the board), and every leaf said it by hand
/// (`features = ["board-entry"]` / `["rtic"]`), which is what the selection
/// package now derives instead.
///
/// Only a feature the crate DECLARES is named (`declares`), so the other
/// boards — whose entry is unconditional — get nothing.
///
/// [`BoardDescriptor::image_framework`]: crate::orchestration::board_descriptor::BoardDescriptor::image_framework
#[must_use]
pub fn entry_surface_features(framework: &str, declares: impl Fn(&str) -> bool) -> Vec<String> {
    let want = if framework == "rtic" {
        "rtic"
    } else {
        "board-entry"
    };
    if declares(want) {
        vec![want.to_string()]
    } else {
        Vec::new()
    }
}

/// phase-535 W6 — the RTIC device crate of each in-tree board that boots
/// RTIC, keyed by any of the board's names, as a checkout-relative directory.
/// `nros::main!`'s RTIC arm names it as the `#[rtic::app(device = …)]` path
/// (`rtic_board_spec_for`).
///
/// Keyed on the descriptor's canonical name, which every name list of the
/// board carries, so an image that says `board = "mps2-an385-baremetal"` +
/// `framework = "rtic"` finds it whichever alias it wrote.
const RTIC_DEVICE_CRATES: &[(&str, &str)] =
    &[("mps2-an385-baremetal", "packages/boards/mps2-an385-pac")];

/// The `rtic` crate line an RTIC entry carries — the pin every hand-written
/// RTIC leaf named.
const RTIC_CRATE_LINE: &str = "rtic = { version = \"2.1\", features = [\"thumbv7-backend\"] }";

/// The dependency lines the image's RESOLVED `framework` needs on the ENTRY
/// crate itself, for an entry `builder::entry` generates.
///
/// The `#[rtic::app]` module `nros::main!` expands names `::rtic` and the
/// device crate from the crate it expands IN, so the board crate re-exporting
/// them would not do: each hand-written RTIC leaf listed both by hand. A
/// generated workspace entry has no hand to list them (phase-535 W6). The
/// framework is the one [`entry_surface_features`] is given; `candidates`
/// (the board's names) only find the device crate. Every other framework
/// gets none.
pub fn framework_entry_deps(
    framework: &str,
    candidates: &[&str],
    nano_ros_root: &Path,
    entry_dir: &Path,
) -> Result<Vec<String>, String> {
    if framework != "rtic" {
        return Ok(Vec::new());
    }
    let (_, dir) = RTIC_DEVICE_CRATES
        .iter()
        .find(|(k, _)| candidates.contains(k))
        .ok_or_else(|| {
            format!(
                "board `{}` boots RTIC but names no RTIC device crate",
                candidates.first().copied().unwrap_or_default()
            )
        })?;
    let name = Path::new(dir)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let rel = super::paths::entry_dep_rel(entry_dir, &nano_ros_root.join(dir))?;
    Ok(vec![
        RTIC_CRATE_LINE.to_string(),
        format!("{name} = {{ path = \"{rel}\" }}"),
    ])
}

/// The board crate's IP link feature — what a board's `default` turns on for
/// its network link (`ethernet` on the mps2 bare-metal and esp32 crates).
pub const IP_LINK_FEATURE: &str = "ethernet";

/// The board crate's transport-less form (GitHub #7695): no link at all, for an
/// image whose RMW has no wire. Declared by the mps2 bare-metal and FreeRTOS
/// crates.
pub const NO_TRANSPORT_FEATURE: &str = "no-transport";

/// The board-crate features an image's declared LINK and RMW imply, applied to
/// `features` (the board features derived so far, defaults included).
///
/// Issue 1305 (phase C). `[image.<id>] transport = "serial"` and `rmw =
/// "xrce"` are image facts, and on the mps2 bare-metal board crate they are
/// also FEATURE choices: `serial` (the CMSDK UART link, which the crate
/// refuses beside `ethernet`) and `xrce-transport` (the XRCE custom transport
/// bound to that UART). The serial and XRCE leaves named both by hand, so a
/// board switch had to edit their manifests; the selection package derives
/// them here instead.
///
/// * `transport = "serial"`, on a board that declares `serial`: the IP link
///   feature leaves the list and `serial` joins it — the same "a serial image
///   has no IP link" rule `leaf_settings::transport_implications_of` applies
///   to the build-script knobs (`NROS_ZENOH_NO_SMOLTCP`, `NROS_LINK_IP`).
/// * `rmw = "xrce"` over that serial link, on a board that declares
///   `xrce-transport`: that feature too. Over an IP link the XRCE client
///   dials the agent itself and needs no board transport.
///
/// * an RMW with no wire (`rmw_has_wire` false: its descriptor states
///   `[rmw.facts] wire = false`, as `local` does), on a board that declares
///   [`NO_TRANSPORT_FEATURE`]: every link feature leaves the list and that one
///   joins it, so the image links no network stack and no serial driver. It
///   wins over a locator, which nothing in such an image dials (GitHub #7695).
///
/// Only a feature the crate DECLARES is named (`declares`), so a board whose
/// link is not a feature choice is left as it was.
///
/// Called for a single-package leaf's selection package and, since phase-531
/// W4, for every workspace entry through `facade::apply_image_link`: the
/// generated entry (`facade::entry_selection`) and an owned entry's adapter
/// (`facade::write_facade`) both take the link from the claimed image's
/// locator, so the workspace scaffold's first image on this board dials the
/// router over its UART.
pub fn image_link_features(
    transport: Option<&str>,
    rmw: &str,
    rmw_has_wire: bool,
    features: &mut Vec<String>,
    declares: impl Fn(&str) -> bool,
) {
    if !rmw_has_wire && declares(NO_TRANSPORT_FEATURE) {
        features.retain(|f| f != IP_LINK_FEATURE && f != "serial");
        features.push(NO_TRANSPORT_FEATURE.to_string());
        return;
    }
    if !nros_orchestration_ir::leaf_system::is_byte_stream_link(transport) || !declares("serial") {
        return;
    }
    features.retain(|f| f != IP_LINK_FEATURE);
    features.push("serial".to_string());
    if rmw == "xrce" && declares("xrce-transport") {
        features.push("xrce-transport".to_string());
    }
}

/// The IMAGE-ONLY dependency lines a board implies: the board crate (with its
/// features), the explicit `nros-platform` platform feature, and the crates
/// the board's crate-root items need.
///
/// Issue 1305 — ONE writer for these lines: a generated workspace entry
/// ([`render_manifest`]) emits them through here (the leaf's selection package,
/// ~~`orchestration::facade::write_leaf_selection`~~, did too until phase-531
/// W7 step 3). `extra_board_features` is what the caller derives on top of the
/// descriptor: the RMW, edition and non-RMW defaults (`facade::derive`, for
/// both roads since RFC-0071 D13), plus the entry-surface and link features
/// on the leaf's.
/// Paths are relative to `from_dir`, the directory of the manifest the lines
/// go into.
///
/// `host_producers` — whether the host board crate gets its census and
/// profile producers (issue 1419 / phase-463 W7). `true` unless the image
/// states `[image.<id>] producers = false` (issue 1340), on the leaf road and
/// on a generated workspace entry alike.
pub fn image_dependency_lines(
    board: &BoardFacts,
    nano_ros_root: &Path,
    from_dir: &Path,
    extra_board_features: &[String],
    host_producers: bool,
) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(krate) = &board.board_crate {
        let rel_path = board
            .crate_path
            .clone()
            .unwrap_or_else(|| format!("packages/boards/{krate}"));
        let rel = super::paths::entry_dep_rel(from_dir, &nano_ros_root.join(&rel_path))?;
        // Issue 1419 — the HOST board's generated entry is a census producer,
        // exactly as the native C/C++ umbrella is (`NanoRosFeatureSet.cmake`
        // turns `metadata-mode` on for cpp + posix + native). Keyed on the
        // CRATE, which is host-only by construction, so no RTOS entry can reach
        // it; the recorder is registered only when `$NROS_CENSUS_OUT` asks.
        let mut features = board.board_features.clone();
        features.extend(extra_board_features.iter().cloned());
        features.extend(host_producer_features(krate, host_producers));
        // No repeats, first occurrence kept, so a workspace entry's line is
        // byte-identical to what it was before this was shared.
        let mut seen = std::collections::BTreeSet::new();
        features.retain(|f| seen.insert(f.clone()));
        let feats = if features.is_empty() {
            String::new()
        } else {
            format!(
                ", features = [{}]",
                features
                    .iter()
                    .map(|f| format!("\"{f}\""))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        };
        // `default-features = false`, because the derived selection
        // (`facade::derive`, carried in `extra_board_features`) is the one
        // place that names the board's RMW (issue 0831). The default
        // `["rmw-zenoh"]` would union with a declared `rmw-cyclonedds`: the
        // image gets two backends and the runtime refuses to pick one. Cargo
        // cannot subtract a default (issue 0270).
        //
        // Nothing is lost. The derivation re-supplies the board's non-RMW
        // defaults (`ethernet` on the mps2/esp32 boards, `image-runtime` — two
        // lang items — on the NuttX ones), and `board_features` above still
        // names whatever this entry needs in its own right.
        out.push(format!(
            "{krate} = {{ path = \"{rel}\", default-features = false{feats} }}"
        ));
    }
    // The platform feature is named EXPLICITLY even when a board crate carries
    // it. The hand-written freertos and zephyr entries both do this, and the
    // reason is feature unification: a board crate's own default may not select
    // the platform when the entry's graph differs, and an unselected platform
    // is a link error a long way from its cause.
    //
    // EXCEPT the bare-metal family. `platform_feature` is the `nros/` UMBRELLA's
    // feature, and there it is the no-op marker `platform-bare-metal` for
    // esp32, mps2 bare-metal and every other no-RTOS kind — a name
    // `nros-platform` does not have, because its concrete platform
    // (`platform-esp32-qemu`, `platform-mps2-an385`) is BOARD-specific and the
    // board crate selects it unconditionally. The two crates share every other
    // platform's name, which is how naming the marker on `nros-platform` went
    // unnoticed until the first generated esp32 entry (phase-445 W5) failed
    // resolution with "`nros-platform` does not have that feature". The
    // hand-written esp32 entry it replaced never named `nros-platform` at all.
    let marker = crate::orchestration::board_descriptor::PlatformKind::BareMetal.platform_feature();
    if board.platform_feature != marker {
        let plat_rel = super::paths::entry_dep_rel(
            from_dir,
            &nano_ros_root.join("packages/platform/nros-platform"),
        )?;
        out.push(format!(
            "nros-platform = {{ path = \"{plat_rel}\", default-features = false, \
             features = [\"{}\"] }}",
            board.platform_feature
        ));
    }

    // Whatever the board's crate-root items need — emitted at all because the
    // descriptor is the only place that knows: the items are verbatim board
    // text (`use panic_semihosting as _;`), so this file cannot infer the
    // crate from them without parsing Rust.
    out.extend(board.crate_root_deps.iter().cloned());
    Ok(out)
}

/// Render `Cargo.toml`.
pub fn render_manifest(
    spec: &EntrySpec,
    board: &BoardFacts,
    entry_dir: &Path,
) -> Result<String, String> {
    let pkg = package_name(&spec.image_id);
    let mut out = String::new();
    // phase-383 W3.b.
    out.push_str(&format!(
        "# GENERATED by `nros build` — DO NOT EDIT.\n\
         #\n\
         # Regenerated from `[image.{}]` on every build. To change what this\n\
         # entry links, edit the launch file or the image declaration.\n\
         #\n\
         # To take ownership instead: `nros materialize {}` — one way, and the\n\
         # builder then leaves it alone.\n\n",
        spec.image_id, spec.image_id
    ));

    // Its OWN workspace root (RFC-0098 D9). There is no `<ws>/Cargo.toml` any
    // more, so without this cargo keeps walking up and the first `[workspace]`
    // it meets claims the entry — in-tree that is the nano-ros root, and cargo
    // refuses with "current package believes it's in a workspace when it's
    // not". An empty table stops the walk here, wherever the workspace lives.
    //
    // It is also where the pkg-index's walk would stop, so `nros::main!` must
    // be TOLD the workspace: every road hands it `NROS_WORKSPACE_ROOT` (cargo:
    // the settings file, `builder::cargo_config`; west: the handoff's `-D`,
    // which the Zephyr module puts on the Rust lane's env — issue 2314). The
    // walk's `.colcon_workspace` pass outranks this table only where the
    // marker exists, which `nros new` writes but an older workspace may lack.
    // Issue 2322 — `_ws` (`paths::WS_LINK`) reaches the workspace's crates from
    // INSIDE this root, so cargo hashes them relative to it. Excluded twice:
    // from the workspace, or every node package under the link would become an
    // implicit member; and from the package, or listing its files would walk
    // the whole workspace through the link.
    out.push_str(&format!(
        "[workspace]\nexclude = [\"{}\"]\n\n",
        super::paths::WS_LINK
    ));
    out.push_str("[package]\n");
    out.push_str(&format!("name = \"{pkg}\"\n"));
    // A fixed version, deliberately: this package is never published and never
    // depended on by version, and a version that moved would churn every
    // consumer's lockfile for no information.
    out.push_str("version = \"0.0.0\"\nedition = \"2024\"\npublish = false\n");
    out.push_str(&format!("exclude = [\"{}\"]\n", super::paths::WS_LINK));
    out.push_str(&format!(
        "description = \"Generated entry for image `{}`.\"\n\n",
        spec.image_id
    ));

    // GitHub #7649 -- the start/stop shape on a hosted board: the host
    // process owns `main` and links this archive, so the package builds a
    // staticlib and no `[[bin]]`. `nros::main!` refuses a start/stop image in
    // a package that builds none. Only `rlib`-free `staticlib`: nothing
    // depends on an entry as a Rust crate.
    if spec.is_start_stop() {
        if board.entry_kind != EntryKind::HostedMain {
            return Err(format!(
                "`[image.{}] entry_shape = \"start-stop\"`: a generated start/stop entry is a \
                 hosted staticlib, and this board's entry is not a hosted `main`. Write the \
                 entry by hand (`src/{}`, `[lib] crate-type = [\"staticlib\"]`) until its \
                 board boots the shape.",
                spec.image_id, pkg,
            ));
        }
        out.push_str("[lib]\n");
        out.push_str("path = \"src/lib.rs\"\ncrate-type = [\"staticlib\"]\n\n"); // source-root: writes
    } else {
        match board.entry_kind {
            // Zephyr owns `main`, so the entry is a staticlib exporting `rust_main`
            // for `rust_cargo_application()`. `[[bin]]` here would produce a
            // Zephyr-forbidden Rust `fn main`.
            EntryKind::ZephyrStaticlib => {
                // `name = "rustapp"` is NOT a choice: zephyr-lang-rust's
                // `rust_cargo_application()` links `librustapp.a` by that fixed
                // name, so a lib named after the package silently produces an
                // archive the Zephyr build never finds. `rlib` rides alongside
                // because the workspace still needs to depend on it as a Rust
                // crate. Both facts read off the hand-written zephyr_entry.
                out.push_str("[lib]\n");
                out.push_str("name = \"rustapp\"\n");
                out.push_str("path = \"src/lib.rs\"\ncrate-type = [\"staticlib\", \"rlib\"]\n\n"); // source-root: writes
            }
            EntryKind::HostedMain | EntryKind::BoardRun => {
                out.push_str("[[bin]]\n");
                out.push_str(&format!("name = \"{pkg}\"\n"));
                out.push_str("path = \"src/main.rs\"\n\n"); // source-root: writes
            }
        }
    }

    // No `[package.metadata.nros.entry]` table (issue 1289): what makes this
    // package an ENTRY is that its image claims it — by NAME, `<id>_entry`,
    // through `leaf_system::claiming_image`, the one predicate the selection
    // facade, `nros check` and `nros::main!` ask. The board is the image's too
    // (RFC-0098 D5).

    // The Zephyr RMW feature (phase-470 W5.a). ONE row and it is the DEFAULT,
    // because a generated application serves one image and the image declares
    // its `rmw`. The hand-written entries carry three rows and let Kconfig
    // choose between them through `EXTRA_CARGO_ARGS`, which is the shape a
    // single package serving every backend needs; per-image, the choice is
    // already made one level up.
    //
    // It is not decoration: `nros::main!`'s Zephyr arm gates
    // `::<backend>::register()` on exactly this feature, and nothing else
    // registers a backend on `target_os = "none"` (issue 0129). See
    // `builder::west_app`.
    if let Some((feature, krate)) = spec.west.as_ref().and_then(|w| w.rmw_feature.as_ref()) {
        out.push_str("[features]\n");
        match krate {
            Some(krate) => {
                out.push_str(&format!("default = [\"{feature}\"]\n"));
                out.push_str(&format!("{feature} = [\"dep:{krate}\"]\n\n"));
            }
            // A backend with no rlib (Cyclone DDS): DECLARED, so the macro's
            // `#[cfg(feature = …)]` names a known feature, and NOT enabled,
            // because its arm calls the cargo road's register crate, which a
            // Zephyr image does not link (the C++ backend registers through
            // the C ABI). Both measured (`builder::west_app`).
            None => out.push_str(&format!("{feature} = []\n\n")),
        }
    }

    out.push_str("[dependencies]\n");

    // RFC-0071 D13 — the features this image's declarations imply are stated
    // HERE, on the entry's own lines. There is no selection package: it kept a
    // hand-written manifest stable across a board, RMW or edition switch, and
    // this manifest is regenerated per image.
    let selection = spec.selection.clone().unwrap_or_default();

    // The umbrella names neither the platform nor the RMW — the board crate
    // brings both (phase-248 C6a). It carries the edition, the capabilities
    // and the type-descriptor marker.
    let nros_rel =
        super::paths::entry_dep_rel(entry_dir, &spec.nano_ros_root.join("packages/api/nros"))?;
    let mut nros_features: Vec<String> = ["alloc", "rmw-cffi", "macros"]
        .iter()
        .map(ToString::to_string)
        .collect();
    nros_features.extend(selection.nros_features.iter().cloned());
    let mut seen = std::collections::BTreeSet::new();
    nros_features.retain(|f| seen.insert(f.clone()));
    let nros_line = format!(
        "nros = {{ path = \"{nros_rel}\", default-features = false, features = [{}] }}",
        quoted_list(&nros_features)
    );
    out.push_str(&mark_derived(&nros_line, &selection.nros_features));
    out.push('\n');

    let board = &board.for_image_panic(spec.panic.as_deref());
    // Only what the derivation ADDED is marked: a feature the descriptor names
    // in its own right stays when the entry is materialised.
    let board_derived: Vec<String> = selection
        .board_features
        .iter()
        .filter(|f| !board.board_features.contains(f))
        .cloned()
        .collect();
    for line in image_dependency_lines(
        board,
        &spec.nano_ros_root,
        entry_dir,
        &selection.board_features,
        spec.host_producers,
    )? {
        let is_board = board
            .board_crate
            .as_ref()
            .is_some_and(|k| line.starts_with(&format!("{k} = ")));
        if is_board {
            out.push_str(&mark_derived(&line, &board_derived));
        } else {
            out.push_str(&line);
        }
        out.push('\n');
    }

    // What the BRINGUP's own declarations require — see `bringup_deps`. A
    // backend crate named here gets the edition and backend capabilities too.
    for dep in &spec.bringup_deps {
        out.push_str(&with_backend_features_marked(
            dep,
            entry_dir,
            &selection.backend_features,
        ));
        out.push('\n');
    }

    // RFC-0071 D15 — a backend the board crate does not link is the entry's
    // own direct path dependency, registered through the macro's `(image)`
    // arm ([`render_source`]). Not on a west half: the west build's backend
    // dependency below is D15's dependency there (amended ruling 2).
    if spec.west.is_none() {
        out.push_str(&image_backend_lines(spec, board, entry_dir)?);
    }

    // Node packages, in launch order. Each is an rlib the macro's emitted
    // `register()` calls reach; `default-features = false` keeps a node from
    // dragging a platform choice into an entry that already made one.
    for (name, dir) in &spec.nodes {
        let rel = super::paths::entry_dep_rel(entry_dir, dir)?;
        // RFC-0121 D9 — the image's features for this node, on its own line.
        let feats = spec
            .node_features
            .get(name)
            .filter(|f| !f.is_empty())
            .map(|f| format!(", features = [{}]", quoted_list(f)))
            .unwrap_or_default();
        out.push_str(&format!(
            "{name} = {{ path = \"{rel}\", default-features = false{feats} }}\n"
        ));
    }

    // A `board-run` entry is `#![no_std]`, so nothing in it can unwind — and on
    // a HOST triple (`threadx-linux`, issue 1759) the precompiled `core` is
    // `panic = "unwind"`, which rustc refuses for a no_std binary ("unwinding
    // panics are not supported without std"). A cross triple's target spec
    // already defaults to abort, so stating it costs those nothing; leaving it
    // out cost `nros new --image tx_linux --board threadx-linux` its first build
    // (phase-517 W10, measured replaying threadx.md on the installed track).
    if board.entry_kind == EntryKind::BoardRun {
        out.push_str("\n[profile.dev]\npanic = \"abort\"\n");
    }
    // Issue 2623 -- `release` is the profile the book's table names: opt-level
    // 3 and fat LTO, which is what the C and C++ images' runtime staticlib is
    // built with (`cmake/NanoRosImageCrate.cmake`). Without it this root took
    // cargo's own `release`, no LTO and 16 codegen units, and a Rust image was
    // 15,508 B larger than the same build with LTO (mps2-an385 FreeRTOS
    // talker). The west half below states its own.
    if spec.west.is_none() {
        out.push_str("\n[profile.release]\n");
        if board.entry_kind == EntryKind::BoardRun {
            out.push_str("panic = \"abort\"\n");
        }
        out.push_str("opt-level = 3\nlto = \"fat\"\ncodegen-units = 1\n");
    }

    // ---- the west application's manifest half (phase-470 W5.a) -------------
    //
    // Everything below is here because the Zephyr road has no `--config` seam:
    // `rust_cargo_application()` composes the cargo command line and we never
    // see it, so four facts every other image carries in `nros-cargo.toml`
    // reach cargo through this file instead (`builder::west_app`).
    if let Some(west) = &spec.west {
        // The backend's line already carries its edition and capabilities
        // (RFC-0071 D9, `backend_link::dependency_features`): west_app wrote
        // it, for any backend crate, so they are marked here rather than added
        // to lines whose key happens to start `nros-rmw-` (issue 2393 — an
        // out-of-tree crate's got none).
        for dep in &west.deps {
            out.push_str(&mark_derived(dep, &west.backend_derived_features));
            out.push('\n');
        }
        if !west.build_deps.is_empty() {
            out.push_str("\n[build-dependencies]\n");
            for dep in &west.build_deps {
                out.push_str(dep);
                out.push('\n');
            }
        }
        // The profile all seven hand-written Zephyr entries carry. A west
        // build is `--release` unless `CONFIG_DEBUG`, and an unsized
        // `opt-level = 3` staticlib is what overflowed the first embedded
        // images this shape was written for.
        out.push_str("\n[profile.release]\nopt-level = \"s\"\nlto = true\ndebug = false\n");
        if !west.patches.is_empty() {
            out.push_str("\n[patch.crates-io]\n");
            for row in &west.patches {
                out.push_str(row);
                out.push('\n');
            }
        }
    }
    Ok(out)
}

/// RFC-0071 D15 — the `[dependencies]` lines for the backends the board crate
/// does not link ([`crate::orchestration::facade::EntrySelection::image_backends`]):
/// a path dependency on each one's `[rmw.provides.cargo] crate`,
/// `default-features = false`, with the edition and capability features the
/// selection derived plus the board's `platform_feature` when the crate
/// declares it. A carried refusal (a cmake-only backend, a crate whose name
/// does not match) is returned here, where the image is known to have no west
/// half. A crate the bringup already names directly (a bridge's backend) is
/// not named twice.
fn image_backend_lines(
    spec: &EntrySpec,
    board: &BoardFacts,
    entry_dir: &Path,
) -> Result<String, String> {
    let Some(selection) = &spec.selection else {
        return Ok(String::new());
    };
    let named: Vec<String> = spec
        .bringup_deps
        .iter()
        .chain(board.crate_root_deps.iter())
        .filter_map(|l| l.split_once('=').map(|(k, _)| k.trim().to_string()))
        .collect();
    let mut out = String::new();
    for row in &selection.image_backends {
        let b = row.clone()?;
        if named.contains(&b.krate) {
            continue;
        }
        let features = crate::orchestration::backend_link::with_platform_features(
            &b.features,
            &b.dir,
            std::slice::from_ref(&board.platform_feature),
        );
        let rel = super::paths::entry_dep_rel(entry_dir, &b.dir)?;
        let line = format!(
            "{} = {{ path = \"{rel}\", default-features = false, features = [{}] }}",
            b.krate,
            quoted_list(&features)
        );
        out.push_str(&mark_derived(&line, &features));
        out.push('\n');
    }
    Ok(out)
}

/// RFC-0071 D15 — the D15 backends this generated entry registers itself,
/// or none on a west half.
fn image_registered_backends(
    spec: &EntrySpec,
) -> Vec<crate::orchestration::backend_link::ImageBackend> {
    if spec.west.is_some() {
        return Vec::new();
    }
    spec.selection
        .iter()
        .flat_map(|s| s.image_backends.iter())
        .filter_map(|r| r.as_ref().ok().cloned())
        .collect()
}

/// `"a", "b"` — a TOML array body.
fn quoted_list(items: &[String]) -> String {
    items
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(", ")
}

/// The trailing comment that marks the features on a dependency line as
/// DERIVED from the image's declarations (RFC-0071 D13). `nros materialize`
/// reads it to hand exactly those features back to the owned entry's adapter
/// crate, so a materialised entry's derivation stays live (RFC-0065 D5).
pub const DERIVED_FEATURES_MARKER: &str = "# nros-derived:";

/// The lines that bracket the registration macros in a generated entry's
/// source, for the same reason as [`DERIVED_FEATURES_MARKER`].
pub const DERIVED_SOURCE_BEGIN: &str = "// nros-derived: begin";
/// See [`DERIVED_SOURCE_BEGIN`].
pub const DERIVED_SOURCE_END: &str = "// nros-derived: end";

/// `line`, with [`DERIVED_FEATURES_MARKER`] naming `derived` when any is
/// present on it.
fn mark_derived(line: &str, derived: &[String]) -> String {
    let named: Vec<&str> = derived
        .iter()
        .filter(|f| line.contains(&format!("\"{f}\"")))
        .map(String::as_str)
        .collect();
    if named.is_empty() {
        line.to_string()
    } else {
        format!("{line} {DERIVED_FEATURES_MARKER} {}", named.join(" "))
    }
}

/// [`with_backend_features`], marked with what it added.
fn with_backend_features_marked(line: &str, entry_dir: &Path, features: &[String]) -> String {
    let out = with_backend_features(line, entry_dir, features);
    if out == line {
        return out;
    }
    let added: Vec<String> = features
        .iter()
        .filter(|f| !line.contains(&format!("\"{f}\"")))
        .cloned()
        .collect();
    mark_derived(&out, &added)
}

/// A dependency line with the backend features added, when it names an
/// `nros-rmw-*` crate (RFC-0071 D13).
///
/// The selection package carried these on its own line for the same crate and
/// let cargo unify them; the entry states them on the line it already has.
/// Each feature is named only where that crate DECLARES it
/// ([`crate::orchestration::facade::crate_declares_feature`]): a bridge links
/// two backends and the edition or a capability may exist on one of them only.
/// Any other line, or a line this cannot read, is returned unchanged.
fn with_backend_features(line: &str, entry_dir: &Path, features: &[String]) -> String {
    let Some((key, _)) = line.split_once('=') else {
        return line.to_string();
    };
    let key = key.trim();
    if features.is_empty() || !key.starts_with("nros-rmw-") {
        return line.to_string();
    }
    let Some(dir) = toml::from_str::<toml::Table>(line)
        .ok()
        .and_then(|t| t.get(key)?.get("path")?.as_str().map(str::to_string))
        .map(|rel| super::paths::lexical_normalize(&entry_dir.join(rel)))
    else {
        return line.to_string();
    };
    let named: Vec<String> = features
        .iter()
        .filter(|f| crate::orchestration::facade::crate_declares_feature(&dir, f))
        .filter(|f| !line.contains(&format!("\"{f}\"")))
        .cloned()
        .collect();
    if named.is_empty() {
        return line.to_string();
    }
    if let Some(at) = line.find("features = [") {
        let at = at + "features = [".len();
        let sep = if line[at..].starts_with(']') {
            ""
        } else {
            ", "
        };
        return format!("{}{}{sep}{}", &line[..at], quoted_list(&named), &line[at..]);
    }
    match line.rfind('}') {
        Some(at) => format!(
            "{}, features = [{}] {}",
            line[..at].trim_end(),
            quoted_list(&named),
            &line[at..]
        ),
        None => line.to_string(),
    }
}

/// Render `src/main.rs` (or `src/lib.rs` for a staticlib: Zephyr's, or a
/// start/stop image's).
#[must_use]
pub fn render_source(spec: &EntrySpec, board: &BoardFacts) -> String {
    let board = &board.for_image_panic(spec.panic.as_deref());
    let mut out = String::new();
    // phase-383 W3.b.
    out.push_str(&format!(
        "// GENERATED by `nros build` — DO NOT EDIT.\n\
         //\n\
         // Regenerated from `[image.{}]`. The launch file is the source of\n\
         // truth for which nodes run; `nros::main!` reads it at COMPILE time,\n\
         // so adding a node there needs no change here.\n\
         //\n\
         // `nros materialize {}` takes ownership of this file, one way.\n\n",
        spec.image_id, spec.image_id
    ));

    // The shell. `no_std` for anything that is not a hosted main; `no_main`
    // only where the board supplies the entry symbol.
    match board.entry_kind {
        EntryKind::HostedMain => {}
        EntryKind::BoardRun => out.push_str("#![no_std]\n#![no_main]\n\n"),
        // Zephyr's C `main` calls into `rust_main`; there is no Rust main to
        // suppress, so `no_main` would be wrong here.
        EntryKind::ZephyrStaticlib => out.push_str("#![no_std]\n\n"),
    }

    // Board boilerplate, verbatim from the descriptor. This is why the emitter
    // needs no per-board branch: `use panic_semihosting as _;` and
    // `esp_app_desc!()` both arrive here without this file knowing either.
    if !board.crate_root_extra.is_empty() {
        out.push_str(board.crate_root_extra.trim_end());
        out.push_str("\n\n");
    }

    // RFC-0071 D13 — the backend registration `nros::main!` expands, defined
    // above it so the expansion reaches it by bare name. It used to live in
    // the image's selection package.
    if let Some(sel) = &spec.selection
        && !sel.registration.is_empty()
    {
        out.push_str(DERIVED_SOURCE_BEGIN);
        out.push('\n');
        // RFC-0071 D15 — the `(image)` arm, only when the image links a
        // backend the board does not; otherwise byte-identical.
        let registration = crate::orchestration::backend_link::with_image_arm(
            &sel.registration,
            &crate::orchestration::backend_link::image_arm(
                &image_registered_backends(spec),
                crate::orchestration::backend_link::Root::Direct,
            ),
        );
        out.push_str(registration.trim_end());
        out.push('\n');
        out.push_str(DERIVED_SOURCE_END);
        out.push_str("\n\n");
    }

    out.push_str("nros::main!(\n");
    if let Some(p) = spec.panic.as_ref().or(board.default_panic.as_ref()) {
        out.push_str(&format!("    panic = \"{p}\",\n"));
    }
    if let Some(f) = &spec.before_boot {
        out.push_str(&format!("    before_boot = {f},\n"));
    }
    out.push_str(&format!("    launch = \"{}\",\n", spec.launch));
    if !spec.args.is_empty() {
        let pairs: Vec<String> = spec
            .args
            .iter()
            .map(|(k, v)| format!("(\"{k}\", \"{v}\")"))
            .collect();
        out.push_str(&format!("    args = [{}],\n", pairs.join(", ")));
    }
    // issue 1439 — a hosted image is a PROCESS a user runs, and the macro's
    // hosted default without this is register-and-exit (`NROS_ENTRY_SPIN_MS`
    // unset = spin 0 ms), so the book's first node opened its session and
    // printed `application complete` without one timer tick. The hand-written
    // `robot_entry` this file replaced (phase-445 W5, b24a33dc4) said
    // `spin = "forever"`; the emitter dropped it. A positive
    // `NROS_ENTRY_SPIN_MS` still bounds the run, so test fixtures keep their
    // per-run control. Only `HostedMain`: a `board-run` / Zephyr entry's board
    // owns the loop, and the macro emits no hosted spin there at all.
    // GitHub #7649 -- a start/stop image has no process of its own to keep
    // alive: the host calls `nros_app_start` and its threads run until
    // `nros_app_stop`.
    if matches!(board.entry_kind, EntryKind::HostedMain) && !spec.is_start_stop() {
        out.push_str("    spin = \"forever\",\n");
    }
    out.push_str(");\n");
    out
}

/// Write the entry package under `parent`, returning its directory.
///
/// **Refuses to touch a materialised entry.** Once a user owns it, the builder
/// leaves it alone — that is the whole contract of D5's escape hatch, and
/// silently regenerating over someone's hand-written `main` would be the worst
/// failure this phase could ship.
pub fn write(spec: &EntrySpec, board: &BoardFacts, parent: &Path) -> Result<PathBuf, String> {
    let dir = parent.join(package_name(&spec.image_id));
    // Issue 2322 — before the materialised early return too: a materialised
    // manifest written by this builder names its workspace crates through it.
    super::paths::ensure_ws_link(&dir)
        .map_err(|e| format!("linking {} to its workspace: {e}", dir.display()))?;
    if super::materialize::is_materialized(&dir) {
        return Ok(dir);
    }
    let manifest = render_manifest(spec, board, &dir)?;
    let source = render_source(spec, board);
    let src_name = match board.entry_kind {
        EntryKind::ZephyrStaticlib => "lib.rs",
        _ if spec.is_start_stop() => "lib.rs",
        _ => "main.rs",
    };

    std::fs::create_dir_all(dir.join("src")) // source-root: writes
        .map_err(|e| format!("creating {}: {e}", dir.join("src").display()))?; // source-root: writes
    write_if_changed(&dir.join("Cargo.toml"), &manifest)?;
    write_if_changed(&dir.join("src").join(src_name), &source)?; // source-root: writes
    Ok(dir)
}

/// Write only when the content differs — an unchanged mtime keeps cargo from
/// rebuilding, and this repo's fixture-staleness rules make a gratuitous touch
/// expensive (CLAUDE.md's mtime treadmill).
fn write_if_changed(path: &Path, body: &str) -> Result<(), String> {
    if std::fs::read_to_string(path).ok().as_deref() == Some(body) {
        return Ok(());
    }
    std::fs::write(path, body).map_err(|e| format!("writing {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {

    /// phase-548 W1 — the platform word and the image id count only when the
    /// board answers to them. `freertos-posix` (platform `freertos`, scaffolded
    /// image id `freertos`) took the mps2 crate through either; it now resolves
    /// to its own, and a board with no key of its own resolves to nothing.
    #[test]
    fn only_the_boards_own_names_pick_its_crate() {
        let posix: Vec<String> = vec!["freertos-posix".into()];
        let c = deploy_candidates("freertos-posix", "freertos", "freertos", &posix);
        assert_eq!(c, vec!["freertos-posix"]);
        assert_eq!(
            macro_board_crate(&c).as_deref(),
            Some("nros-board-freertos-posix")
        );
        // The `freertos` platform word is the mps2 board's alias: it must not
        // answer for another FreeRTOS board. mps3 has its own crate (#6203);
        // s32z270 has none, so nothing answers.
        let mps3: Vec<String> = vec!["mps3-an536-freertos".into()];
        let c = deploy_candidates("mps3-an536-freertos", "freertos", "freertos", &mps3);
        assert_eq!(
            macro_board_crate(&c).as_deref(),
            Some("nros-board-mps3-an536-freertos"),
            "the mps2 alias must not answer for mps3"
        );
        let s32z: Vec<String> = vec!["s32z270-freertos".into(), "s32z270".into()];
        let c = deploy_candidates("s32z270-freertos", "freertos", "freertos", &s32z);
        assert_eq!(
            macro_board_crate(&c),
            None,
            "the mps2 alias must not answer for s32z270"
        );
        // An alias the board is written by still finds the key another alias is.
        let threadx: Vec<String> = vec!["threadx".into(), "threadx-linux".into()];
        let c = deploy_candidates("threadx", "native", "threadx-linux", &threadx);
        assert_eq!(
            macro_board_crate(&c).as_deref(),
            Some("nros-board-threadx-linux")
        );
    }

    /// The framework an mps2-an385 bare-metal image resolves, as
    /// `BoardDescriptor::image_framework` asks it: the descriptor lists
    /// `frameworks = ["owned-spin", "rtic"]`, `board` is the word the image
    /// wrote and `declared` its `framework`.
    fn mps2_framework(board: &str, declared: Option<&str>) -> Result<&'static str, String> {
        nros_orchestration_ir::image_framework(
            declared,
            &nros_orchestration_ir::BoardBoot::for_key(board, &["owned-spin", "rtic"], None),
        )
    }

    /// phase-517 W2, then phase-562 W2/W4 — the entry surface follows the
    /// image's RESOLVED framework, so an image id that is itself a board key
    /// cannot pick it: only the image's own `framework` does, whatever order
    /// the candidates are searched in.
    #[test]
    fn the_entry_surface_follows_the_resolved_framework_not_the_search_order() {
        let fw = mps2_framework("mps2-an385-baremetal", Some("rtic")).unwrap();
        assert_eq!(fw, "rtic");
        assert_eq!(
            entry_surface_features(fw, |_| true),
            vec!["rtic".to_string()]
        );
        // `[image.rtic] board = "mps2-an385-baremetal"` with no `framework`:
        // the id says RTIC and is not what was declared.
        let fw = mps2_framework("mps2-an385-baremetal", None).unwrap();
        assert_eq!(fw, "owned-spin");
        assert_eq!(
            entry_surface_features(fw, |_| true),
            vec!["board-entry".to_string()]
        );
        // A crate that declares neither feature gets none.
        assert!(entry_surface_features("rtic", |_| false).is_empty());
    }

    /// phase-535 W6 — an RTIC image gives the entry `rtic` and its device
    /// crate, found by any of the board's names; a direct-exec image of the
    /// same board gives neither.
    #[test]
    fn an_rtic_image_gives_the_entry_rtic_and_its_device_crate() {
        let root = Path::new("/r");
        let entry = Path::new("/r/ws/build/c/x_entry");
        for names in [
            &["mps2-an385-baremetal", "baremetal", "bare-metal"][..],
            &["mps2-an385-baremetal"][..],
        ] {
            let rtic = framework_entry_deps("rtic", names, root, entry).unwrap();
            assert_eq!(rtic.len(), 2, "{rtic:?}");
            assert!(rtic[0].starts_with("rtic = "), "{rtic:?}");
            assert_eq!(
                rtic[1],
                "mps2-an385-pac = { path = \"../../../../packages/boards/mps2-an385-pac\" }"
            );
        }
        assert!(
            framework_entry_deps("owned-spin", &["mps2-an385-baremetal"], root, entry)
                .unwrap()
                .is_empty()
        );
        assert!(framework_entry_deps("rtic", &["linux"], root, entry).is_err());
    }

    use nros_orchestration_ir::{ResolvedSchedTask, ResolvedSchedTaskTable};

    use super::*;

    #[test]
    fn the_board_crate_follows_the_first_candidate_the_macro_resolves() {
        // `[image.linux_service_server] board = "linux"`: the id is not a
        // board key, the board is — and the macro resolves the SAME way
        // (`nros::main!` tries the image's board, then its id).
        assert_eq!(
            macro_board_crate(&["linux", "linux_service_server", "posix"]).as_deref(),
            Some("nros-board-linux")
        );
    }

    #[test]
    fn a_generated_manifest_states_no_deploy() {
        // RFC-0098 D5 retired `[package.metadata.nros.entry] deploy`; the
        // image is found by the entry's NAME (`leaf_system::claiming_image`).
        // Issue 1289 retired the table too: the claim is what makes an entry.
        let m =
            render_manifest(&spec(), &hosted(), Path::new("/ws/build/posix/linux_entry")).unwrap();
        assert!(!m.contains("[package.metadata.nros"), "{m}");
        assert!(!m.contains("deploy"), "{m}");
    }

    /// RFC-0071 D13 — the entry states the derived features itself and names
    /// no selection package; the registration macros sit above `nros::main!`.
    #[test]
    fn the_entry_states_its_own_selection_and_registration() {
        let mut s = spec();
        s.selection = Some(crate::orchestration::facade::EntrySelection {
            nros_features: vec!["needs-type-descriptors".into(), "ros-humble".into()],
            board_features: vec!["rmw-cyclonedds".into(), "ros-humble".into()],
            backend_features: vec!["ros-humble".into()],
            registration:
                "#[allow(unused_macros)]\nmacro_rules! __nros_register_backends { () => {{}}; }\n"
                    .into(),
            image_backends: Vec::new(),
        });
        let m = render_manifest(
            &s,
            &hosted(),
            Path::new("/ws/build/posix-cyclonedds/linux_entry"),
        )
        .unwrap();
        assert!(!m.contains("_nros_selection"), "{m}");
        assert!(
            m.contains(
                "features = [\"alloc\", \"rmw-cffi\", \"macros\", \"needs-type-descriptors\", \"ros-humble\"]"
            ),
            "{m}"
        );
        assert!(
            m.contains("default-features = false, features = [\"rmw-cyclonedds\", \"ros-humble\""),
            "{m}"
        );
        let src = render_source(&s, &hosted());
        let reg = src
            .find("macro_rules! __nros_register_backends")
            .expect("registration");
        assert!(reg < src.find("nros::main!(").unwrap(), "{src}");
    }

    /// A backend dependency line gains the backend features its crate
    /// declares; any other line is left alone.
    #[test]
    fn a_backend_line_gains_only_the_features_its_crate_declares() {
        let t = tempfile::tempdir().unwrap();
        let be = t.path().join("rmw/nros-rmw-zenoh");
        std::fs::create_dir_all(&be).unwrap();
        std::fs::write(
            be.join("Cargo.toml"),
            "[package]\nname = \"nros-rmw-zenoh\"\n[features]\nros-humble = []\n",
        )
        .unwrap();
        let entry = t.path().join("e");
        let feats = vec!["ros-humble".to_string(), "safety-e2e".to_string()];
        assert_eq!(
            with_backend_features(
                "nros-rmw-zenoh = { path = \"../rmw/nros-rmw-zenoh\", default-features = false, optional = true }",
                &entry,
                &feats,
            ),
            "nros-rmw-zenoh = { path = \"../rmw/nros-rmw-zenoh\", default-features = false, optional = true, features = [\"ros-humble\"] }"
        );
        assert_eq!(
            with_backend_features(
                "nros-rmw-zenoh = { path = \"../rmw/nros-rmw-zenoh\", features = [\"platform-zephyr\"] }",
                &entry,
                &feats,
            ),
            "nros-rmw-zenoh = { path = \"../rmw/nros-rmw-zenoh\", features = [\"ros-humble\", \"platform-zephyr\"] }"
        );
        let other = "zephyr = \"0.1.0\"";
        assert_eq!(with_backend_features(other, &entry, &feats), other);
    }

    fn spec() -> EntrySpec {
        EntrySpec {
            image_id: "linux".to_string(),
            launch: "demo_bringup:system.launch.xml".to_string(),
            args: BTreeMap::new(),
            panic: None,
            before_boot: None,
            host_producers: true,
            nodes: vec![
                (
                    "talker_pkg".to_string(),
                    PathBuf::from("/ws/src/talker_pkg"),
                ),
                (
                    "listener_pkg".to_string(),
                    PathBuf::from("/ws/src/listener_pkg"),
                ),
            ],
            node_features: BTreeMap::new(),
            nano_ros_root: PathBuf::from("/nros"),
            selection: None,
            bringup_deps: Vec::new(),
            west: None,
            entry_shape: None,
        }
    }

    fn hosted() -> BoardFacts {
        BoardFacts {
            entry_kind: EntryKind::HostedMain,
            board_crate: Some("nros-board-linux".to_string()),
            crate_path: None,
            board_features: Vec::new(),
            platform_feature: "platform-posix".to_string(),
            crate_root_extra: String::new(),
            crate_root_deps: Vec::new(),
            default_panic: None,
            own_panic_root_extra: String::new(),
            own_panic_root_deps: Vec::new(),
        }
    }

    fn freertos() -> BoardFacts {
        BoardFacts {
            entry_kind: EntryKind::BoardRun,
            board_crate: Some("nros-board-mps2-an385-freertos".to_string()),
            crate_path: None,
            board_features: Vec::new(),
            platform_feature: "platform-freertos".to_string(),
            crate_root_extra: String::new(),
            crate_root_deps: Vec::new(),
            default_panic: Some("own".to_string()),
            own_panic_root_extra: "use panic_semihosting as _;".to_string(),
            own_panic_root_deps: vec!["panic-semihosting = \"0.6\"".to_string()],
        }
    }

    const DIR: &str = "/ws/build/posix-zenoh/linux_entry";

    // ---- RFC-0071 D15 (phase-545 W2) ---------------------------------------

    fn d15_sys(
        image: &str,
        rmw: &str,
        extra: &str,
    ) -> crate::orchestration::cargo_metadata_schema::SystemToml {
        toml::from_str(&format!(
            "[system]\nname = \"demo\"\nrmw = \"zenoh\"\ndomain_id = 0\n\
             features = [\"safety\"]\n{extra}\n[image.{image}]\nboard = \"linux\"\nrmw = \"{rmw}\"\n"
        ))
        .unwrap()
    }

    /// `spec()` for `image`, against this checkout, with the selection the
    /// facade derives through `rmws` for `board_crate`.
    fn d15_spec(
        rmws: &crate::orchestration::rmw_index::RmwIndex,
        image: &str,
        sys: &crate::orchestration::cargo_metadata_schema::SystemToml,
        board_crate: &str,
    ) -> EntrySpec {
        let root = cargo_nano_ros::rmw_resolver::test_support::checkout();
        let board = root.join("packages/boards").join(board_crate);
        let mut s = spec();
        s.image_id = image.to_string();
        s.nano_ros_root = root.clone();
        s.nodes.clear();
        s.selection = Some(
            crate::orchestration::facade::entry_selection_in(
                rmws,
                &root,
                &[],
                &package_name(image),
                sys,
                &root,
                Some(&board),
            )
            .expect("selection"),
        );
        s
    }

    /// D15 — an out-of-tree `acme` on a board with no `rmw-acme`: the entry
    /// path-depends on the descriptor's crate at the scan's directory, with
    /// the edition, its capability feature and the board's platform feature,
    /// and the macro's `(image)` arm registers it.
    #[test]
    fn an_out_of_tree_backend_is_the_entrys_own_dependency_and_registration() {
        let ws = tempfile::tempdir().unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::acme_index(ws.path());
        let sys = d15_sys("linux_acme", "acme", "");
        let s = d15_spec(&idx, "linux_acme", &sys, "nros-board-linux");
        let entry_dir = ws.path().join("build/posix-acme/linux_acme_entry");
        let m = render_manifest(&s, &hosted(), &entry_dir).expect("renders");
        let line = m
            .lines()
            .find(|l| l.starts_with("acme-rmw = "))
            .unwrap_or_else(|| panic!("no acme-rmw dependency: {m}"));
        assert!(
            line.contains("path = \"_ws/src/acme_rmw\"")
                && line.contains("default-features = false")
                && line.contains("\"ros-humble\"")
                && line.contains("\"acme-safety\"")
                && line.contains("\"platform-posix\""),
            "{line}"
        );
        let doc: toml::Value = toml::from_str(&m).expect("a manifest");
        assert!(doc["dependencies"].get("acme-rmw").is_some());
        let src = render_source(&s, &hosted());
        assert!(
            src.contains("    (image) => {{\n        let _ = ::acme_rmw::register();\n    }};"),
            "{src}"
        );
        // The bridge arm is unchanged and still names it (a direct dep now).
        assert!(
            src.contains("() => {{\n        let _ = ::acme_rmw::register();"),
            "{src}"
        );
    }

    /// D15 — an in-tree linux image: the board links zenoh, so nothing is
    /// added and the registration is the facade's, byte for byte.
    #[test]
    fn an_in_tree_image_gains_no_dependency_and_no_image_arm() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let sys = d15_sys("linux", "zenoh", "");
        let s = d15_spec(&idx, "linux", &sys, "nros-board-linux");
        let sel = s.selection.clone().unwrap();
        assert!(sel.image_backends.is_empty(), "{:?}", sel.image_backends);
        let m = render_manifest(&s, &hosted(), Path::new(DIR)).expect("renders");
        assert!(!m.contains("nros-rmw-zenoh"), "{m}");
        let src = render_source(&s, &hosted());
        assert!(!src.contains("(image)"), "{src}");
        assert!(src.contains(sel.registration.trim_end()), "{src}");
    }

    /// D15 — a linux bridge still registers its `bridge_entry_deps` through
    /// the unchanged `()` arm; the board links both backends, so there is no
    /// `(image)` arm.
    #[test]
    fn a_bridge_image_still_registers_its_bridge_backends() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        let sys = d15_sys(
            "linux",
            "zenoh",
            "\n[[domain]]\nname = \"zen\"\nrmw = \"zenoh\"\n\n\
             [[domain]]\nname = \"dds\"\nrmw = \"cyclonedds\"\n\n\
             [[bridge]]\nname = \"gw\"\nfrom = \"zenoh:zen\"\nto = \"cyclonedds:dds\"\n",
        );
        let s = d15_spec(&idx, "linux", &sys, "nros-board-linux");
        assert!(s.selection.as_ref().unwrap().image_backends.is_empty());
        let src = render_source(&s, &hosted());
        assert!(!src.contains("(image)"), "{src}");
        let unit = src.split("(gated)").next().unwrap();
        assert!(
            unit.contains("let _ = ::nros_rmw_zenoh::register();")
                && unit.contains("let _ = ::nros_rmw_cyclonedds_sys::register();"),
            "{src}"
        );
    }

    /// D15 / amended ruling 3 — cyclonedds names no `crate`, so on a board
    /// without `rmw-cyclonedds` a cargo-rooted image is refused with D7's
    /// message. With a west half the west build's dependency is D15's and
    /// nothing is refused.
    #[test]
    fn a_cmake_only_backend_the_board_does_not_link_is_refused() {
        let idx = cargo_nano_ros::rmw_resolver::test_support::in_tree_index();
        // `d15_sys` declares `safety`, which cyclonedds does not carry and the
        // selection refuses (issue 2487) before D15's question is asked. This
        // test is about the backend link, so it declares no capability.
        let mut sys = d15_sys("freertos", "cyclonedds", "");
        sys.system.features.clear();
        let mut s = d15_spec(&idx, "freertos", &sys, "nros-board-mps2-an385-freertos");
        let e = render_manifest(&s, &freertos(), Path::new(DIR)).unwrap_err();
        assert!(
            e.contains("backend `cyclonedds` provides only a cmake target")
                && e.contains("`sys_crate` bridge"),
            "{e}"
        );
        s.west = Some(crate::builder::west_app::WestApp::default());
        render_manifest(&s, &freertos(), Path::new(DIR)).expect("a west half is not D15's");
        assert!(!render_source(&s, &freertos()).contains("(image)"));
    }

    /// D15 / amended ruling 3 — a crate whose directory holds another package
    /// is refused when the entry is written.
    #[test]
    fn a_backend_crate_name_mismatch_is_refused_for_the_entry() {
        let ws = tempfile::tempdir().unwrap();
        let idx = cargo_nano_ros::rmw_resolver::test_support::acme_index(ws.path());
        let manifest = ws.path().join("src/acme_rmw/Cargo.toml");
        let raw = std::fs::read_to_string(&manifest).unwrap();
        std::fs::write(
            &manifest,
            raw.replace("name = \"acme-rmw\"", "name = \"other-rmw\""),
        )
        .unwrap();
        let sys = d15_sys("linux_acme", "acme", "");
        let s = d15_spec(&idx, "linux_acme", &sys, "nros-board-linux");
        let e = render_manifest(&s, &hosted(), Path::new(DIR)).unwrap_err();
        assert!(e.contains("is `other-rmw`"), "{e}");
    }

    #[test]
    fn a_hosted_entry_is_a_bin_with_no_no_std() {
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(m.contains("[[bin]]"), "{m}");
        let s = render_source(&spec(), &hosted());
        assert!(!s.contains("no_std"), "a hosted main is std: {s}");
        assert!(s.contains("nros::main!("), "{s}");
    }

    /// Issue 1419 -- the host entry is the census PRODUCER, so its board crate
    /// carries the recorder; an RTOS entry never does.
    #[test]
    fn only_the_host_entry_links_the_census_recorder() {
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(
            m.contains("nros-board-linux = { path = ")
                && m.contains("features = [\"census\", \"profile\"]"),
            "the host entry turns on `nros-board-linux/census` and `/profile`: {m}"
        );
        let m = render_manifest(&spec(), &freertos(), Path::new(DIR)).expect("renders");
        assert!(
            // `"profile"` the FEATURE — a board-run entry's `[profile.*]`
            // tables (panic = "abort") are not the profiler.
            !m.contains("census") && !m.contains("\"profile\""),
            "an RTOS entry never links the recorder or the profiler (phase-463 W7): {m}"
        );
    }

    /// Issue 1340 -- `[image.<id>] producers = false` reaches a GENERATED
    /// workspace entry too: the host board line drops the recorder and the
    /// profiler. It used to be honoured on the leaf road only.
    #[test]
    fn producers_false_leaves_the_host_entry_without_the_recorder() {
        let mut off = spec();
        off.host_producers = false;
        let m = render_manifest(&off, &hosted(), Path::new(DIR)).expect("renders");
        assert!(m.contains("nros-board-linux = { path = "), "{m}");
        assert!(
            !m.contains("census") && !m.contains("\"profile\""),
            "`producers = false` must drop `census` and `profile`: {m}"
        );
    }

    #[test]
    fn a_hosted_entry_keeps_spinning_after_registration() {
        // issue 1439 — without this the macro's hosted default is
        // register-and-exit, and the book's first node never ticked a timer.
        let s = render_source(&spec(), &hosted());
        assert!(s.contains("spin = \"forever\""), "{s}");
    }

    /// GitHub #7649 -- a start/stop image's generated entry is the staticlib
    /// a host process links: a `[lib]` building `staticlib` and no `[[bin]]`,
    /// the macro in `src/lib.rs`, std (the hosted board), and no hosted spin,
    /// since the host's calls to the two exports own the lifetime.
    #[test]
    fn a_start_stop_image_generates_a_staticlib_entry() {
        let mut s = spec();
        s.entry_shape = Some("start-stop");
        let m = render_manifest(&s, &hosted(), Path::new(DIR)).expect("renders");
        assert!(
            m.contains("[lib]\npath = \"src/lib.rs\"\ncrate-type = [\"staticlib\"]\n"),
            "{m}"
        );
        assert!(
            !m.contains("[[bin]]"),
            "a start/stop entry has no main: {m}"
        );
        let src = render_source(&s, &hosted());
        assert!(!src.contains("no_std") && !src.contains("no_main"), "{src}");
        assert!(src.contains("nros::main!("), "{src}");
        assert!(!src.contains("spin ="), "{src}");

        let tmp = tempfile::tempdir().unwrap();
        let dir = write(&s, &hosted(), tmp.path()).expect("writes");
        assert!(dir.join("src/lib.rs").is_file());
        assert!(!dir.join("src/main.rs").exists());
        assert_eq!(
            crate::cmd::build_next::cargo_staticlib_name(&dir).as_deref(),
            Some("linux_entry"),
            "the build road reads the archive the manifest builds"
        );
    }

    /// GitHub #7649 -- only a hosted board's generated entry takes the shape;
    /// any other refuses, naming the hand-written road, rather than writing a
    /// staticlib with a shell nobody measured.
    #[test]
    fn a_start_stop_image_on_a_board_run_entry_is_refused() {
        let mut s = spec();
        s.entry_shape = Some("start-stop");
        let e = render_manifest(&s, &freertos(), Path::new(DIR)).expect_err("refused");
        assert!(
            e.contains("entry_shape = \"start-stop\"") && e.contains("crate-type"),
            "{e}"
        );
    }

    #[test]
    fn a_board_run_entry_is_no_std_no_main() {
        let s = render_source(&spec(), &freertos());
        assert!(s.contains("#![no_std]"), "{s}");
        assert!(s.contains("#![no_main]"), "{s}");
        // The board owns the loop; the macro emits no hosted spin here.
        assert!(!s.contains("spin ="), "{s}");
    }

    #[test]
    fn a_zephyr_entry_is_a_staticlib_and_not_no_main() {
        // Zephyr's C main calls rust_main, so there is no Rust main to
        // suppress — `no_main` would be wrong, and `[[bin]]` would produce a
        // Zephyr-forbidden `fn main`.
        let mut b = hosted();
        b.entry_kind = EntryKind::ZephyrStaticlib;
        b.board_crate = None;
        b.platform_feature = "platform-zephyr".to_string();

        let m = render_manifest(&spec(), &b, Path::new(DIR)).expect("renders");
        assert!(m.contains("[lib]"), "{m}");
        assert!(m.contains("crate-type = [\"staticlib\", \"rlib\"]"), "{m}");
        assert!(
            m.contains("name = \"rustapp\""),
            "zephyr-lang-rust links librustapp.a by FIXED name; a lib named \
             after the package produces an archive it never finds: {m}"
        );
        assert!(!m.contains("[[bin]]"), "{m}");

        let s = render_source(&spec(), &b);
        assert!(s.contains("#![no_std]"), "{s}");
        assert!(!s.contains("no_main"), "Zephyr owns main: {s}");
    }

    /// phase-535 W0 — `panic = "platform"` on a board whose panic crate is a
    /// crate-root item: the generated entry must drop the crate (and its
    /// dependency), or `nros::main!`'s handler is the second one (E0152).
    #[test]
    fn a_non_own_panic_drops_the_boards_panic_crate() {
        let mut s = spec();
        s.panic = Some("platform".to_string());
        let src = render_source(&s, &freertos());
        assert!(!src.contains("panic_semihosting"), "{src}");
        assert!(src.contains("panic = \"platform\""), "{src}");
        let m = render_manifest(&s, &freertos(), Path::new(DIR)).expect("renders");
        assert!(!m.contains("panic-semihosting"), "{m}");

        // Unstated: the board default (`own`) keeps both halves.
        let src = render_source(&spec(), &freertos());
        assert!(src.contains("use panic_semihosting as _;"), "{src}");
        let m = render_manifest(&spec(), &freertos(), Path::new(DIR)).expect("renders");
        assert!(m.contains("panic-semihosting"), "{m}");
    }

    #[test]
    fn board_boilerplate_comes_from_the_descriptor_not_from_this_file() {
        // The property that keeps this emitter board-agnostic: adding a board
        // adds a descriptor, never a branch here.
        let s = render_source(&spec(), &freertos());
        assert!(s.contains("use panic_semihosting as _;"), "{s}");

        let mut esp = freertos();
        esp.crate_root_extra =
            "use esp_backtrace as _;\nnros_board_esp32_qemu::esp_bootloader_esp_idf::esp_app_desc!();"
                .to_string();
        let s2 = render_source(&spec(), &esp);
        assert!(s2.contains("esp_app_desc!()"), "{s2}");
    }

    #[test]
    fn node_packages_from_the_launch_file_become_dependencies() {
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(
            m.contains("talker_pkg = { path = \"_ws/src/talker_pkg\""),
            "{m}"
        );
        assert!(m.contains("listener_pkg = "), "{m}");
        assert!(m.contains("default-features = false"), "{m}");
    }

    #[test]
    fn the_entry_is_a_cargo_root_of_its_own() {
        // GitHub #7057 — this table is what lets a user keep a root
        // `[workspace]` above `build/`: cargo's upward walk stops at the entry,
        // so the user's root never claims it. Remove it and every image under
        // an authored root fails with "current package believes it's in a
        // workspace when it's not".
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        let table = m
            .split("\n[")
            .find(|t| t.starts_with("workspace]"))
            .unwrap_or_else(|| panic!("no `[workspace]` table: {m}"));
        assert!(table.contains("exclude = [\"_ws\"]"), "{table}");
    }

    #[test]
    fn every_path_is_relative() {
        // W3.c — an absolute path is a manifest that only builds on the machine
        // that wrote it.
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        // A quoted value starting with `/` is the actual defect. Checking for
        // the substring "/nros/" instead would fire on the CORRECT relative
        // path `../../../../nros/packages/api/nros` — the first version of this
        // assertion did exactly that.
        assert!(
            !m.contains("= \"/") && !m.contains("path = \"/"),
            "no dependency path may be absolute: {m}"
        );
        assert!(m.contains("../"), "relative paths present: {m}");
    }

    #[test]
    fn the_platform_feature_is_always_named_explicitly() {
        // Both hand-written embedded entries do this. A board crate's own
        // default may not select the platform once the entry's feature graph
        // differs, and an unselected platform is a link error far from its
        // cause.
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(m.contains("nros-platform = "), "{m}");
        assert!(m.contains("\"platform-posix\""), "{m}");
    }

    #[test]
    fn the_bare_metal_marker_is_never_named_on_nros_platform() {
        // esp32's umbrella feature is the marker `platform-bare-metal`;
        // `nros-platform` has no such feature (the board crate selects
        // `platform-esp32-qemu` itself), so naming it fails resolution.
        let mut esp = freertos();
        esp.board_crate = Some("nros-board-esp32-qemu".to_string());
        esp.platform_feature = "platform-bare-metal".to_string();
        let m = render_manifest(&spec(), &esp, Path::new(DIR)).expect("renders");
        assert!(!m.contains("nros-platform = "), "{m}");
        assert!(
            m.contains("nros-board-esp32-qemu = "),
            "the board crate still is: {m}"
        );
    }

    /// Issue 2849 -- a board copied out of tree from the shipped `linux`
    /// descriptor is in no table; its `[board.entry] type` names the crate the
    /// macro's path reaches, so the entry depends on it. A type naming another
    /// crate wins over the table, as it does in the macro.
    #[test]
    fn the_board_crate_follows_the_descriptors_stated_type_first() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = crate::orchestration::board_descriptor::BoardCatalog::load(&root)
            .expect("shipped board catalog");
        let linux = catalog
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == "linux"))
            .expect("the linux descriptor")
            .clone();

        let mut copied = linux.clone();
        copied.names = vec!["my-linux".into()];
        let f = BoardFacts::from_descriptor_for(&copied, &["my-linux", "posix"]);
        assert_eq!(f.board_crate.as_deref(), Some("nros-board-linux"));

        let mut own = linux;
        own.names = vec!["my-board".into()];
        own.entry
            .as_mut()
            .expect("linux states [board.entry]")
            .board_type = Some("::my_board::MyBoard".into());
        let f = BoardFacts::from_descriptor_for(&own, &["my-board", "linux", "posix"]);
        assert_eq!(f.board_crate.as_deref(), Some("my-board"));
    }

    #[test]
    fn the_board_crate_comes_from_the_macros_mapping_not_the_descriptor() {
        // The `linux` descriptor declares NO board_crate, but
        // board_path_for("linux") returns ::nros_board_linux::LinuxBoard —
        // which the macro emits, so it must be in scope or the entry does not
        // compile. Two sources for one fact; this picks the checkable one.
        assert_eq!(
            macro_board_crate(&["linux"]).as_deref(),
            Some("nros-board-linux")
        );
        assert_eq!(
            macro_board_crate(&["zephyr"]).as_deref(),
            Some("nros-board-zephyr")
        );
        assert_eq!(macro_board_crate(&["not-a-board"]), None);
        // `posix` is the PLATFORM, never a board key; `native` no longer is
        // one (phase-500 W1). Issue 1109: this asserted `None` for `linux`
        // and leaned on the fallback chain to rescue it.
        assert_eq!(macro_board_crate(&["posix"]), None);
        assert_eq!(macro_board_crate(&["native"]), None);
        assert_eq!(
            macro_board_crate(&["robot1", "linux", "posix"]).as_deref(),
            Some("nros-board-linux"),
            "an image named something else falls back to its board"
        );
    }

    #[test]
    fn launch_args_reach_the_macro() {
        // How an image selects a MACHINE: linux_robot1_entry and _robot2
        // differ only here.
        let mut s = spec();
        s.args.insert("host".to_string(), "robot1".to_string());
        let src = render_source(&s, &hosted());
        assert!(src.contains("args = [(\"host\", \"robot1\")]"), "{src}");
    }

    #[test]
    fn image_features_land_on_their_node_dependency_line_only() {
        let mut s = spec();
        s.node_features
            .insert("talker_pkg".to_string(), vec!["link-tls".to_string()]);
        let m = render_manifest(&s, &hosted(), Path::new("/ws/build/linux")).unwrap();
        let talker = m.lines().find(|l| l.starts_with("talker_pkg = ")).unwrap();
        let listener = m
            .lines()
            .find(|l| l.starts_with("listener_pkg = "))
            .unwrap();
        assert!(
            talker.ends_with("default-features = false, features = [\"link-tls\"] }"),
            "{talker}"
        );
        assert!(!listener.contains("features = ["), "{listener}");
        let plain = render_manifest(&spec(), &hosted(), Path::new("/ws/build/linux")).unwrap();
        assert!(!plain.contains("link-tls"));
    }

    #[test]
    fn a_before_boot_hook_is_forwarded_as_a_path() {
        let mut s = spec();
        s.before_boot = Some("talker_pkg::open_can".to_string());
        assert!(render_source(&s, &freertos()).contains("before_boot = talker_pkg::open_can,"));
        assert!(!render_source(&spec(), &freertos()).contains("before_boot"));
    }

    /// phase-517 W10 — a no_std board-run entry aborts on panic in both
    /// profiles (a host-triple `core` would otherwise demand unwinding); a
    /// hosted main keeps std's default.
    #[test]
    fn a_board_run_entry_aborts_on_panic() {
        let m = render_manifest(&spec(), &freertos(), Path::new(DIR)).expect("renders");
        assert!(
            m.contains("[profile.dev]\npanic = \"abort\"")
                && m.contains("[profile.release]\npanic = \"abort\""),
            "{m}"
        );
        let h = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(!h.contains("panic = \"abort\""), "{h}");
    }

    /// Issue 2623 -- `release` is opt-level 3 with fat LTO and one codegen
    /// unit on every cargo entry, as the C/C++ runtime staticlib builds it.
    #[test]
    fn the_release_profile_is_fat_lto() {
        for (what, board) in [("board-run", freertos()), ("hosted", hosted())] {
            let m = render_manifest(&spec(), &board, Path::new(DIR)).expect("renders");
            let rel = m.split("[profile.release]\n").nth(1).unwrap_or_default();
            assert!(
                rel.contains("opt-level = 3\nlto = \"fat\"\ncodegen-units = 1\n"),
                "{what}: {m}"
            );
        }
    }

    /// phase-517 W10 — a board whose crate root links the panic handler
    /// states the policy that goes with it; an image that states nothing gets
    /// it, and an image that states one keeps its own.
    #[test]
    fn the_board_panic_policy_applies_when_the_image_states_none() {
        let mut board = freertos();
        board.default_panic = Some("own".to_string());
        assert!(render_source(&spec(), &board).contains("panic = \"own\""));
        let mut s = spec();
        s.panic = Some("halt".to_string());
        let src = render_source(&s, &board);
        assert!(src.contains("panic = \"halt\""), "{src}");
        assert!(!src.contains("panic = \"own\""), "{src}");
    }

    #[test]
    fn a_panic_policy_is_forwarded_when_declared() {
        let mut board = freertos();
        board.default_panic = None;
        let mut s = spec();
        s.panic = Some("own".to_string());
        assert!(render_source(&s, &board).contains("panic = \"own\""));
        // Absent leaves the macro's own default rather than inventing one.
        assert!(!render_source(&spec(), &board).contains("panic ="));
    }

    #[test]
    fn the_package_name_is_derived_from_the_image() {
        assert_eq!(package_name("linux"), "linux_entry");
        // An image id may carry characters a crate name cannot.
        assert_eq!(package_name("esp32-qemu"), "esp32_qemu_entry");
    }

    #[test]
    fn generation_refuses_to_touch_a_materialized_entry() {
        // The worst failure this phase could ship is silently regenerating over
        // someone's hand-written main.
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path();
        let dir = parent.join("linux_entry");
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "// MINE\n").unwrap();
        super::super::materialize::Stamp::current("linux", "linux", "posix", "hosted-main")
            .write(&dir)
            .unwrap();

        let got = write(&spec(), &hosted(), parent).expect("returns the dir");
        assert_eq!(got, dir);
        assert_eq!(
            std::fs::read_to_string(dir.join("src/main.rs")).unwrap(),
            "// MINE\n",
            "a materialised entry must survive byte-for-byte"
        );
    }

    #[test]
    fn writing_twice_does_not_touch_the_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = write(&spec(), &hosted(), tmp.path()).expect("first");
        let m1 = std::fs::metadata(dir.join("Cargo.toml"))
            .unwrap()
            .modified()
            .unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        write(&spec(), &hosted(), tmp.path()).expect("second");
        let m2 = std::fs::metadata(dir.join("Cargo.toml"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(
            m1, m2,
            "unchanged content must not rewrite (mtime treadmill)"
        );
    }

    #[test]
    fn the_generated_files_say_how_to_take_ownership() {
        let m = render_manifest(&spec(), &hosted(), Path::new(DIR)).expect("renders");
        assert!(m.contains("DO NOT EDIT"), "{m}");
        assert!(
            m.contains("nros materialize linux"),
            "names the escape: {m}"
        );
        assert!(render_source(&spec(), &hosted()).contains("nros materialize linux"));
    }

    // ---- phase-470 W5.b2: the derived board features (issue 1288) ----------

    fn sched_task(name: &str, class: Option<&str>, deadline_us: Option<u64>) -> ResolvedSchedTask {
        ResolvedSchedTask {
            name: name.to_string(),
            priority: 0,
            stack_bytes: None,
            spin_period_us: None,
            preempt_threshold: None,
            time_slice_us: None,
            sched_class: None,
            class: class.map(str::to_string),
            period_us: None,
            budget_us: None,
            deadline_us,
            deadline_policy: None,
            core: None,
            members: Vec::new(),
        }
    }

    /// The board crate that actually has these two features.
    fn zephyr_board(f: &str) -> bool {
        matches!(f, "sched_tasks" | "zephyr-edf")
    }

    #[test]
    fn a_multi_sched_task_image_with_a_real_time_deadline_gets_both_features() {
        // `realtime-rust`'s shape, and the one entry in the tree that names
        // these by hand: `[tasks.high] class = "real_time"` +
        // `[tasks.high.zephyr] deadline = "10000us"`, plus a plain `low`.
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", Some("real_time"), Some(10_000)),
                sched_task("low", None, None),
            ],
        };
        assert_eq!(
            schedule_board_features(Some(&table), zephyr_board),
            vec!["sched_tasks".to_string(), "zephyr-edf".to_string()]
        );
    }

    #[test]
    fn sched_tasks_without_a_deadline_does_not_reach_for_edf() {
        // `zephyr-edf` gates a call whose body is
        // `if class == real_time { if let Some(us) = deadline_us }`. With no
        // deadline that call can do nothing, so naming the feature would be a
        // dep edge standing in for a fact nobody stated.
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", Some("real_time"), None),
                sched_task("low", None, None),
            ],
        };
        assert_eq!(
            schedule_board_features(Some(&table), zephyr_board),
            vec!["sched_tasks".to_string()]
        );
    }

    #[test]
    fn a_deadline_on_a_non_real_time_sched_task_does_not_reach_for_edf() {
        // Same reason, the other half of the consumer's own condition.
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", Some("best_effort"), Some(10_000)),
                sched_task("low", None, None),
            ],
        };
        assert_eq!(
            schedule_board_features(Some(&table), zephyr_board),
            vec!["sched_tasks".to_string()]
        );
    }

    #[test]
    fn the_degenerate_single_default_sched_task_is_not_a_sched_task_image() {
        // `resolve_sched_tasks` synthesises exactly one `default` sched task whenever a
        // node declares callback groups without a `[tiers]` table. The macro's
        // Zephyr arm filters that case out with `is_single_sched_task()` and takes
        // the plain register+spin path, so the board needs no `sched_tasks`. Six of
        // the seven Rust Zephyr entries are this case and none names the
        // feature.
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![sched_task(
                nros_orchestration_ir::DEFAULT_SCHED_TASK,
                None,
                None,
            )],
        };
        assert!(schedule_board_features(Some(&table), zephyr_board).is_empty());
        // And an image whose model resolved no table at all.
        assert!(schedule_board_features(None, zephyr_board).is_empty());
    }

    #[test]
    fn a_board_crate_that_declares_neither_feature_is_named_nothing() {
        // The guard is what keeps this function free of a per-board branch:
        // `sched_tasks` / `zephyr-edf` live on `nros-board-zephyr` alone, and a
        // feature a crate does not declare is a cargo RESOLUTION error, not a
        // warning — so emitting one would break every non-Zephyr sched-task image
        // (freertos, nuttx, threadx all run sched tasks without these names).
        let table = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", Some("real_time"), Some(10_000)),
                sched_task("low", None, None),
            ],
        };
        assert!(schedule_board_features(Some(&table), |_| false).is_empty());
    }

    /// The two feature NAMES are literals here, and `declares` makes a wrong
    /// one silent rather than loud — which is the one way this derivation can
    /// rot. The asymmetry the doc-comment describes does not cover a RENAME:
    /// drop `sched_tasks` and the macro's `run_sched_tasks` call fails to compile (loud),
    /// but drop `zephyr-edf` and the image simply stops asking the kernel for
    /// EDF and falls through to the cooperative monitor, with no diagnostic
    /// anywhere. So the names are asserted against the crate that owns them,
    /// through the same reader the derivation uses.
    #[test]
    fn the_board_crate_still_declares_the_two_features_this_derives() {
        let board = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../packages/boards/nros-board-zephyr");
        assert!(
            board.join("Cargo.toml").is_file(),
            "nros-board-zephyr not at {}",
            board.display()
        );
        for f in ["sched_tasks", "zephyr-edf"] {
            assert!(
                crate::orchestration::facade::crate_declares_feature(&board, f),
                "`nros-board-zephyr` no longer declares `{f}`; \
                 `schedule_board_features` names it as a literal and `declares` \
                 would now drop it silently"
            );
        }
    }

    /// Issue 2017 -- a multi-sched-task schedule is a LEVEL image, and a FreeRTOS
    /// board crate turns the kernel's time slicing off for it; a single-sched-task
    /// one keeps the default. Asserted against the crates that own the
    /// feature, through the same reader the derivation uses.
    #[test]
    fn a_level_image_asks_a_freertos_board_for_the_level_kernel() {
        let boards =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../packages/boards");
        let multi = ResolvedSchedTaskTable {
            sched_tasks: vec![
                sched_task("high", Some("real_time"), None),
                sched_task("low", None, None),
            ],
        };
        let single = ResolvedSchedTaskTable {
            sched_tasks: vec![sched_task(
                nros_orchestration_ir::DEFAULT_SCHED_TASK,
                None,
                None,
            )],
        };
        for b in [
            "nros-board-freertos",
            "nros-board-mps2-an385-freertos",
            "nros-board-mps3-an536-freertos",
            "nros-board-s32z270-freertos",
        ] {
            let dir = boards.join(b);
            let declares = |f: &str| crate::orchestration::facade::crate_declares_feature(&dir, f);
            assert!(
                declares("level-image"),
                "`{b}` no longer declares `level-image`"
            );
            assert_eq!(
                schedule_board_features(Some(&multi), declares),
                vec!["level-image".to_string()],
                "{b}"
            );
            assert!(
                schedule_board_features(Some(&single), declares).is_empty(),
                "{b}"
            );
        }
    }

    /// Issue 1305 — the serial and XRCE leaves' hand-written board features,
    /// derived from the image.
    #[test]
    fn a_serial_image_swaps_the_ip_link_for_serial_and_xrce_adds_its_transport() {
        let mps2 = |f: &str| ["ethernet", "serial", "xrce-transport", "board-entry"].contains(&f);
        let mut f = vec!["ethernet".to_string(), "rmw-zenoh".to_string()];
        image_link_features(Some("serial"), "zenoh", true, &mut f, mps2);
        assert_eq!(f, ["rmw-zenoh", "serial"]);

        let mut f = vec!["ethernet".to_string()];
        image_link_features(Some("serial"), "xrce", true, &mut f, mps2);
        assert_eq!(f, ["serial", "xrce-transport"]);
    }

    #[test]
    fn an_ip_image_or_a_board_without_the_feature_is_left_alone() {
        let mps2 = |f: &str| ["ethernet", "serial", "xrce-transport"].contains(&f);
        // No transport, or an IP one: the board keeps its IP link, and XRCE
        // over IP needs no board transport.
        for t in [None, Some("tcp"), Some("udp")] {
            let mut f = vec!["ethernet".to_string()];
            image_link_features(t, "xrce", true, &mut f, mps2);
            assert_eq!(f, ["ethernet"], "transport {t:?}");
        }
        // A board whose link is no feature choice (the RTOS crates) gets
        // nothing, serial or not.
        let mut f = vec!["rmw-zenoh".to_string()];
        image_link_features(Some("serial"), "xrce", true, &mut f, |_| false);
        assert_eq!(f, ["rmw-zenoh"]);
    }

    /// The literals [`image_link_features`] names, asked of the board crate
    /// that has them — a rename there would otherwise make `declares` drop
    /// them silently.
    #[test]
    fn the_mps2_board_crate_still_declares_the_link_features_this_derives() {
        let board = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../packages/boards/nros-board-mps2-an385");
        assert!(board.join("Cargo.toml").is_file(), "{}", board.display());
        for f in [
            IP_LINK_FEATURE,
            "serial",
            "xrce-transport",
            NO_TRANSPORT_FEATURE,
        ] {
            assert!(
                crate::orchestration::facade::crate_declares_feature(&board, f),
                "`nros-board-mps2-an385` no longer declares `{f}`"
            );
        }
        let freertos = board.with_file_name("nros-board-mps2-an385-freertos");
        assert!(
            crate::orchestration::facade::crate_declares_feature(&freertos, NO_TRANSPORT_FEATURE),
            "`nros-board-mps2-an385-freertos` no longer declares `{NO_TRANSPORT_FEATURE}`"
        );
    }

    /// GitHub #7695 -- an RMW with no wire takes the board's transport-less
    /// form, whatever link the board defaults to or a locator names; an RMW
    /// with one, or a board without the form, is left to the rules above.
    #[test]
    fn a_wireless_rmw_takes_the_transport_less_form() {
        let mps2 = |f: &str| ["ethernet", "serial", NO_TRANSPORT_FEATURE].contains(&f);
        for t in [None, Some("serial"), Some("tcp")] {
            let mut f = vec!["ethernet".to_string(), "board-entry".to_string()];
            image_link_features(t, "local", false, &mut f, mps2);
            assert_eq!(f, ["board-entry", NO_TRANSPORT_FEATURE], "transport {t:?}");
        }
        // A wired RMW never gets it.
        let mut f = vec!["ethernet".to_string()];
        image_link_features(None, "zenoh", true, &mut f, mps2);
        assert_eq!(f, ["ethernet"]);
        // A board without the form keeps its link: its own build refuses or
        // carries the image, never this derivation.
        let mut f = vec!["ethernet".to_string()];
        image_link_features(None, "local", false, &mut f, |f| f == "ethernet");
        assert_eq!(f, ["ethernet"]);
    }
}
