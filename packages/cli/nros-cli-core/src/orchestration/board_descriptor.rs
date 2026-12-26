//! Data-driven board profiles (Phase 195.C).
//!
//! The `nros` CLI is shipped from a *separate* repo, so it must carry **no**
//! baked-in knowledge of the nano-ros workspace layout. Every per-board fact
//! — which board crate to depend on, the rustc target, the `.cargo/config.toml`
//! body, the kernel-port / libc paths, the generated entry-point shape — lives
//! in a `nros-board.toml` descriptor *in the workspace* and is read at runtime.
//!
//! Discovery is uniform: every `packages/boards/*/nros-board.toml` is loaded
//! (crate-backed boards put the file in their crate dir; the crate-less host
//! boards — `posix`, `zephyr` — get a descriptor-only dir under
//! `packages/boards/`). A file holds a `[[board]]` array so one crate can back
//! several boards (e.g. `nros-board-nuttx-qemu` → arm virt + rv-virt,
//! differing only by `chip`).
//!
//! Layout paths in `cargo_config` are stored **relative** and written with the
//! `${workspace}` placeholder; the CLI substitutes the workspace root it
//! discovered at render time, so the binary stays workspace-agnostic.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Resolved platform identity for a `(board, target)` pair.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PlatformKind {
    Posix,
    Freertos,
    BareMetal,
    Nuttx,
    Zephyr,
    ThreadxLinux,
    ThreadxRiscv64,
    Stm32,
    /// ChibiOS/RT (GitHub #7726): the `nros-platform-chibios` C port.
    Chibios,
}

impl PlatformKind {
    /// The kebab-case token this variant deserializes from — the spelling that
    /// appears as `platform = "…"` in `nros-board.toml`.
    ///
    /// phase-341 W2 needs it because a leaf's `[package.metadata.nros.entry]
    /// deploy` is matched against the descriptor's `platform` (the mapping
    /// the retired `check-board-cargo-config-applied` gate used). Written as
    /// an exhaustive match rather than a serde round-trip so adding a variant
    /// is a compile error here instead of a silently unmatched board;
    /// `platform_kebab_round_trips` proves the two spellings agree.
    /// The `nros/<feature>` this platform selects.
    ///
    /// RFC-0064 R5 D6 / phase-375 W8. Every board stated this, and 3 of 12
    /// stated something that is NOT `platform-<platform>`: esp32 (retired,
    /// phase-521 W6) selected `platform-bare-metal`, and BOTH ThreadX variants select
    /// `platform-threadx`. That is not three exceptions to a rule — it is the
    /// rule, which is a property of the PLATFORM and was being copied onto
    /// every board that uses it, where it could be got wrong.
    ///
    /// Deliberately NOT moved into a `config/<platform>/nros-platform.toml`,
    /// which is where the wave's original wording put it. There is no
    /// `config/stm32/`, and both ThreadX kinds map to one feature, so the
    /// mapping is keyed on this ENUM rather than on a directory. A descriptor
    /// per platform would have needed a directory that does not exist for the
    /// exact cases that made the field worth moving.
    pub fn platform_feature(self) -> &'static str {
        match self {
            PlatformKind::Posix => "platform-posix",
            PlatformKind::Freertos => "platform-freertos",
            // Stm32 is an out-of-tree platform kind with no in-tree board; it
            // takes the bare-metal feature like every other no-RTOS target. Listed EXPLICITLY rather than via a `_` arm, so
            // the next kind added has to make this choice on purpose.
            PlatformKind::BareMetal | PlatformKind::Stm32 => "platform-bare-metal",
            PlatformKind::Nuttx => "platform-nuttx",
            PlatformKind::Zephyr => "platform-zephyr",
            PlatformKind::ThreadxLinux | PlatformKind::ThreadxRiscv64 => "platform-threadx",
            PlatformKind::Chibios => "platform-chibios",
        }
    }

    /// How this platform's images are linked.
    ///
    /// 13 of 15 rows said `none` and the two that said `nuttx-staging` are the
    /// two NuttX rows — a platform fact stated fifteen times.
    pub fn link_kind(self) -> LinkKind {
        match self {
            PlatformKind::Nuttx => LinkKind::NuttxStaging,
            _ => LinkKind::None,
        }
    }

    pub fn kebab(self) -> &'static str {
        match self {
            PlatformKind::Posix => "posix",
            PlatformKind::Freertos => "freertos",
            PlatformKind::BareMetal => "bare-metal",
            PlatformKind::Nuttx => "nuttx",
            PlatformKind::Zephyr => "zephyr",
            PlatformKind::ThreadxLinux => "threadx-linux",
            PlatformKind::ThreadxRiscv64 => "threadx-riscv64",
            PlatformKind::Stm32 => "stm32",
            PlatformKind::Chibios => "chibios",
        }
    }

    /// The variant whose [`kebab`](Self::kebab) is `token`, or `None`.
    pub fn from_kebab(token: &str) -> Option<Self> {
        [
            PlatformKind::Posix,
            PlatformKind::Freertos,
            PlatformKind::BareMetal,
            PlatformKind::Nuttx,
            PlatformKind::Zephyr,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
            PlatformKind::Stm32,
            PlatformKind::Chibios,
        ]
        .into_iter()
        .find(|k| k.kebab() == token)
    }

    /// Every built-in kind's [`kebab`](Self::kebab), for a refusal to list.
    pub fn all_kebabs() -> Vec<&'static str> {
        [
            PlatformKind::Posix,
            PlatformKind::Freertos,
            PlatformKind::BareMetal,
            PlatformKind::Nuttx,
            PlatformKind::Zephyr,
            PlatformKind::ThreadxLinux,
            PlatformKind::ThreadxRiscv64,
            PlatformKind::Stm32,
        ]
        .iter()
        .map(|k| k.kebab())
        .collect()
    }

    /// The built-in family a platform NAME builds as.
    ///
    /// Issue 2310, user ruling 2026-11-12 (option 3): "resolve an out-of-tree
    /// platform via `inherits` to a built-in family; refuse with a fix hint
    /// when the chain hits none". A built-in name is its own family. Any other
    /// name is looked up through `inherits_of` (a platform descriptor's
    /// `inherits`, as written: `None` = no descriptor answers, `Some(None)` =
    /// one does and inherits nothing), and the walk follows the AUTHORED
    /// strings until one is a built-in kind. The authored string, not the
    /// directory it resolves to, because `nros-platform-threadx` answers to
    /// both `threadx-linux` and `threadx-riscv64`.
    ///
    /// The enum stays closed on purpose: `link_kind` and `board_family` choose
    /// CLI code paths, so a platform that differs from every family in those
    /// still needs a variant here.
    pub fn resolve_family(
        name: &str,
        inherits_of: &dyn Fn(&str) -> Option<Option<String>>,
    ) -> Result<Self, String> {
        use crate::diag::{Diag, DiagExt};
        // Every refusal here is NROS-0005 (a platform that reaches no
        // built-in family); each names the specific fix as its `help`.
        let refuse = |detail: String, help: String| {
            Diag::PlatformNoFamily
                .refusal(detail)
                .help(help)
                .to_string()
        };
        let families = Self::all_kebabs().join(", ");
        let mut chain: Vec<String> = Vec::new();
        let mut cur = name.to_string();
        loop {
            if let Some(kind) = Self::from_kebab(&cur) {
                return Ok(kind);
            }
            if chain.contains(&cur) {
                chain.push(cur);
                return Err(refuse(
                    format!(
                        "platform `{name}`: its `inherits` chain loops ({})",
                        chain.join(" -> ")
                    ),
                    format!(
                        "end the chain at a built-in family: set `inherits` in one of these \
                         platforms' nros-platform.toml to one of: {families}"
                    ),
                ));
            }
            chain.push(cur.clone());
            match inherits_of(&cur) {
                None if chain.len() == 1 => {
                    return Err(refuse(
                        format!(
                            "platform `{name}` is not a built-in platform ({families}), and \
                             no nros-platform.toml on the platform search path answers to it"
                        ),
                        format!(
                            "scaffold it with `nros new platform {name} --inherits <family>`, \
                             or name a built-in platform"
                        ),
                    ));
                }
                None => {
                    return Err(refuse(
                        format!(
                            "platform `{name}`: its `inherits` chain ({}) names `{cur}`, which \
                             is not a built-in platform ({families}) and which no \
                             nros-platform.toml answers to",
                            chain.join(" -> ")
                        ),
                        format!(
                            "correct the `inherits` that names `{cur}`, or scaffold it with \
                             `nros new platform {cur} --inherits <family>`"
                        ),
                    ));
                }
                Some(None) => {
                    return Err(refuse(
                        format!(
                            "platform `{name}` is not a built-in platform, and its `inherits` \
                             chain ({}) reaches none, so nano-ros does not know which family's \
                             build rules it takes",
                            chain.join(" -> ")
                        ),
                        format!(
                            "add `inherits = \"<family>\"` to the nros-platform.toml of \
                             `{cur}`, where <family> is one of: {families}"
                        ),
                    ));
                }
                Some(Some(parent)) => cur = parent,
            }
        }
    }

    /// The `PLATFORM` token `nros_feature_set()` (cmake/NanoRosFeatureSet.cmake)
    /// accepts for this platform — what a generated cmake root passes as
    /// `NROS_PLATFORM` and `nano_ros_workspace(PLATFORM …)`.
    ///
    /// Not [`kebab`](Self::kebab) with `-` replaced by `_`: that rule held for
    /// `threadx-linux` / `threadx-riscv64` and produced `bare_metal` for
    /// `bare-metal`, which `nros_feature_set` refuses (it takes `baremetal` or
    /// `bare-metal`). It was unreachable until `nros new` wrote a workspace
    /// (phase-531 W3/W4) and put a C bare-metal image on the generated root.
    /// `Stm32` takes the bare-metal arm, as [`platform_feature`](Self::platform_feature)
    /// does; the catch-all would ask for a `platform-stm32` feature no crate has.
    pub fn cmake_feature_set(self) -> &'static str {
        match self {
            PlatformKind::Posix => "posix",
            PlatformKind::Freertos => "freertos",
            PlatformKind::BareMetal | PlatformKind::Stm32 => "baremetal",
            PlatformKind::Nuttx => "nuttx",
            PlatformKind::Zephyr => "zephyr",
            PlatformKind::ThreadxLinux => "threadx_linux",
            PlatformKind::ThreadxRiscv64 => "threadx_riscv64",
            // GitHub #7726 -- no cmake road yet (`cmake_deploy` is `None`), so
            // nothing hands this token to `nros_feature_set()`.
            PlatformKind::Chibios => "chibios",
        }
    }

    /// The C/C++ DEPLOY token this platform is built with — the
    /// `NROS_PLATFORM` module axis (`cmake/platform/nano-ros-<x>.cmake`,
    /// with the host spelled `native`), which is a platform FAMILY, not a
    /// board: both ThreadX platforms are `threadx`, the board beside it picks
    /// which (RFC-0093 §3).
    ///
    /// phase-445 W3: a C/C++ leaf that states its board in `system.toml`
    /// no longer states this token at all; `nros ws leaf-system` derives it
    /// here.
    ///
    /// This is also the boundary where `bare-metal` becomes `baremetal`, and the
    /// two are deliberately different NAMESPACES rather than a drift to converge
    /// (issue 1512): `baremetal` is the CMake platform-MODULE token
    /// (`cmake/platform/nano-ros-baremetal.cmake`, `NROS_PLATFORM`, and the
    /// `-baremetal` stack suffix RFC-0093 R2 puts in every board NAME), while
    /// `bare-metal` is the cargo-feature / descriptor spelling (`config/bare-metal/`,
    /// `platform = "bare-metal"`, [`kebab`](Self::kebab),
    /// `nros-rmw-zenoh/platform-bare-metal`). This function already translates two
    /// others of the same kind — `Posix` -> `linux` (the host board, phase-500), both ThreadX kinds ->
    /// `threadx` — so a per-namespace spelling is what it is FOR.
    /// `nros_feature_set()`'s bare-metal arm accepts both.
    ///
    /// `None` means "a leaf on this platform does not derive a
    /// `NROS_PLATFORM` from its board". `Stm32` has no in-tree board at all.
    pub fn cmake_deploy(self) -> Option<&'static str> {
        Some(match self {
            PlatformKind::Posix => "linux",
            PlatformKind::Freertos => "freertos",
            PlatformKind::BareMetal => "baremetal",
            PlatformKind::Nuttx => "nuttx",
            PlatformKind::Zephyr => "zephyr",
            PlatformKind::ThreadxLinux | PlatformKind::ThreadxRiscv64 => "threadx",
            // GitHub #7726 -- the ChibiOS board builds on the cargo road only.
            PlatformKind::Stm32 | PlatformKind::Chibios => return None,
        })
    }

    /// The RTOS family this platform runs, or `None` for a platform with no
    /// RTOS.
    ///
    /// Issue 1285 follow-up. This bridges the board-CATALOG namespace (an
    /// `[image.*] board` id resolved to its descriptor) to the sched task vocabulary.
    /// The sched task key is then `BoardFamily::sched_task_rtos_key`, the same spelling
    /// the entry namespace reads out of `BOARD_KEYS`. The CLI's `codegen-system`
    /// used to take a SUBSTRING of the image board id instead, and read
    /// `native_sim/native/64` (a Zephyr board) as the host.
    ///
    /// `Posix` is the host platform, whose family is `Native` and whose sched task key
    /// is `posix`. `freertos-posix` is `Freertos` here, because its nodes run
    /// as FreeRTOS tasks. Exhaustive, so a new kind has to choose.
    ///
    /// Issue 3049 -- the mapping is `nros_entry_lower::family_for_platform`,
    /// the one `nros::main!` reads an image's descriptor `platform` through,
    /// so the CLI and the macro cannot answer a board's family differently.
    /// (Bare metal has a family for its C/C++ entry, phase-553 W4; its sched
    /// task key is still the empty one. `stm32` has none.)
    pub fn board_family(self) -> Option<nros_entry_lower::BoardFamily> {
        nros_entry_lower::family_for_platform(self.kebab())
    }

    /// Does an image on this platform honor the per-entry executor sizing the
    /// entry bake emits?
    ///
    /// Issue 1397 — the CLI's half of
    /// [`executor_sizing::board_honors_entry_sizing`](nros_orchestration_ir::executor_sizing::board_honors_entry_sizing),
    /// which answers the same question in the entry board-KEY namespace. Both
    /// route to [`BoardFamily::honors_entry_sizing`], so the two namespaces
    /// cannot disagree about one fact;
    /// `the_two_namespaces_agree_about_who_honors_entry_sizing` (in
    /// `model_ingest`) holds them together over every board key.
    pub fn honors_entry_sizing(self) -> bool {
        self.board_family()
            .is_some_and(nros_entry_lower::BoardFamily::honors_entry_sizing)
    }

    /// The `[tasks.<name>.<rtos>]` key this platform's images read.
    /// [`NO_RTOS_SCHED_TASK_KEY`](nros_entry_lower::NO_RTOS_SCHED_TASK_KEY) for a
    /// platform with no RTOS.
    pub fn sched_task_rtos_key(self) -> &'static str {
        self.board_family().map_or(
            nros_entry_lower::NO_RTOS_SCHED_TASK_KEY,
            nros_entry_lower::BoardFamily::sched_task_rtos_key,
        )
    }
}

/// Rust toolchain a generated package pins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Toolchain {
    /// Stable rustc with a prebuilt target — no `rust-toolchain.toml`.
    Stable,
    /// Pinned nightly + `rust-src` for `-Z build-std`.
    Nightly,
    /// Xtensa `+esp` espup toolchain (ESP32-S3).
    Esp,
}

/// External libraries the generated `build.rs` must link.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LinkKind {
    /// Board crate / cargo handles all linking.
    None,
    /// NuttX staging-archive group-link + dramboot linker script.
    NuttxStaging,
    /// The board's CMake toolchain links the image (a vendor linker such as
    /// TI Arm Clang's `tiarmlnk`, with the vendor's command file), and rustc
    /// never does. Every image on the board takes the CMake road, a pure-Rust
    /// one included; a cargo leaf on it is refused. No platform derives it: it
    /// is a fact about the board's toolchain, so a board states it.
    // #6204.
    Cmake,
}

/// Shape of the generated package's entry point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum EntryKind {
    /// Hosted Rust `fn main` (posix / threadx-linux host).
    HostedMain,
    /// `<board>::run(cfg, closure)` on a bare-metal / RTOS target.
    BoardRun,
    /// Rust staticlib consumed by zephyr-lang-rust `rust_cargo_application()`.
    ZephyrStaticlib,
}

// phase-351 W6 — ~~`NetStack`~~ (`rtos-owned` / `nanoros-owned`) is GONE. It was
// parsed and never read from the day it was added, and it answered the wrong
// question: "who brings up NIC+IP", not "which stack", so nothing could act on
// it. `supported_netstacks` (W4) answers the question consumers actually ask
// and IS read — by `resolve_netstack`, by `nros ws board-facts`, and by
// `check-site-config`.

/// The per-board pieces the entry-point renderer interpolates into the shared
/// board-run entry shape. `None` path interpolation here — these reference only
/// Generated entry-point pieces for a board whose entry is not the default.
///
/// `crate_root_extra`, `crate_root_deps` and `closure_extra` are **rung 3 of
/// RFC-0064's customization ladder** — the escape hatch, not ordinary config.
/// Rungs 1 and 2 are a declared flag and a `#[no_mangle]` hook; rung 3 is "own
/// the file", and these three are how a board owns part of a generated one.
///
/// The RFC's rule about rung 3 applies to them: **it must always exist.** A
/// declarative model that cannot be escaped is worse than none, because real
/// boards always have one thing nobody anticipated, and if the only answer is
/// "patch nano-ros" the model failed exactly when it mattered.
///
/// phase-375 W8 asked for these to be RENAMED to say they are the escape hatch.
/// They are not, and the reason is worth recording: a rename is churn in every
/// out-of-tree descriptor that uses one, buying a label this doc-comment
/// already carries and that a reader meets in the same place. The fields that
/// WERE renamed in that wave (`target_contains` ->
/// `disambiguate_by_target`) changed what a reader would conclude from the
/// name; these do not.
/// the board crate name.
#[derive(Debug, Clone, Deserialize)]
pub struct BoardEntry {
    /// Board rlib invoked as `<crate>::run(<crate>::Config::default(), ..)`.
    ///
    /// DERIVED from `board_crate` when omitted — see
    /// [`BoardDescriptor::apply_conventions`].
    #[serde(default)]
    pub crate_name: String,
    /// The board crate's marker type, as `nros::main!` names it
    /// (`"::my_board::MyBoard"`), RFC-0135 D2. `nros build` hands it to the
    /// generated entry as `NROS_BOARD_TYPE`, which the macro reads before its
    /// compiled-in table, so a board package outside nano-ros states it here,
    /// once. The descriptor is the board's one face (RFC-0064 R5 D4): a
    /// `[package.metadata.nros.board]` copy in the crate is refused.
    #[serde(default, rename = "type")]
    pub board_type: Option<String>,
    /// Attribute(s) + `fn` signature line(s) preceding the fn body.
    ///
    /// DEFAULTS to the `#[unsafe(no_mangle)] extern "C" fn main() -> !` shape
    /// that 4 of 7 boards state verbatim.
    #[serde(default)]
    pub signature: String,
    /// Crate-root `use`s / items pinned above the entry (panic handler, etc.).
    #[serde(default)]
    pub crate_root_extra: String,
    /// Cargo dependencies the [`Self::crate_root_extra`] items need, as
    /// `name = <spec>` lines in manifest spelling.
    ///
    /// **One fact, one place.** `crate_root_extra = "use panic_semihosting as
    /// _;"` names a crate, and a crate-root `use` of a crate nothing depends on
    /// does not compile. While every entry was hand-written a human supplied
    /// both halves and they could not drift apart; the moment the entry became
    /// GENERATED, the descriptor had one half and no way to express the other,
    /// and `nros build freertos` emitted `use panic_semihosting as _;` into a
    /// manifest with no `panic-semihosting` (phase-383 W9.b, found by migrating
    /// `examples/workspaces/rust`).
    ///
    /// Kept as raw manifest lines rather than a structured type because a
    /// dependency spec is already a small language — `"0.6"`, `{ version =
    /// "~0.18.0", features = [...] }` — and re-modelling it here would be a
    /// second grammar to keep in step with cargo's.
    #[serde(default)]
    pub crate_root_deps: Vec<String>,
    /// The RFC-0077 panic policy a GENERATED entry takes when its image states
    /// none — `"own"` on a board whose [`Self::crate_root_extra`] already
    /// brings the `#[panic_handler]` (`use panic_semihosting as _;`).
    ///
    /// Same "one fact, one place" as [`Self::crate_root_deps`]: the line that
    /// links a panic crate and the policy that keeps `nros::main!` from
    /// emitting a SECOND handler are halves of one fact. With only the first
    /// in the descriptor, every image that did not repeat `panic = "own"` —
    /// which `nros new --image <id> --board mps2-an385-freertos` never writes —
    /// failed to compile with `E0152: duplicate lang item panic_impl`
    /// (phase-517 W10, found replaying `freertos.md`). An image's own `panic`
    /// still wins.
    #[serde(default)]
    pub panic: Option<String>,
    /// Crate-root items that ARE the board's `#[panic_handler]`
    /// (`use panic_semihosting as _;`) — emitted only when the image's
    /// effective panic policy is `own` (its own `panic`, else [`Self::panic`]).
    ///
    /// Separate from [`Self::crate_root_extra`] because the two answer
    /// different questions: `extern crate zephyr;` is needed whatever the
    /// policy, while a panic crate collides (`E0152`) with the handler
    /// `nros::main!(panic = "platform" | "halt")` emits. Before this split the
    /// leaf road cleared EVERY crate-root item for a non-`own` image (dropping
    /// `extern crate zephyr;` with the panic crate) and the generated-entry
    /// road cleared none, so `panic = "platform"` on mps2-an385-freertos
    /// compiled as a leaf and failed as a workspace image (phase-535 W0).
    #[serde(default)]
    pub own_panic_root_extra: String,
    /// Manifest lines for the crates [`Self::own_panic_root_extra`] names.
    #[serde(default)]
    pub own_panic_root_deps: Vec<String>,
    /// Builder-chain suffix appended inside the closure; empty for most boards.
    #[serde(default)]
    pub closure_extra: String,
}

/// Declared board capabilities (RFC-0042 D2 / phase-241 wave C). The single
/// source of truth for what a board provides; the generator (241.C.2) lowers
/// each to the right per-platform mechanism — `-D NROS_PLATFORM_HAS_*` for
/// baremetal/threadx, Kconfig (`prj.conf`) for zephyr, etc. — instead of the
/// per-RTOS-header self-`#define`s + the one hand-set cmake `-D` they replace.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct BoardCapabilities {
    /// Board has a usable heap allocator. Drives the canonical malloc/free +
    /// `NROS_PLATFORM_HAS_MALLOC` (and `!NROS_NO_DYNAMIC_MEMORY` on bare-metal).
    #[serde(default)]
    pub heap: bool,
    /// Board provides atomic load/store. Drives `NROS_PLATFORM_HAS_ATOMICS`.
    #[serde(default)]
    pub atomics: bool,
    /// Board has threads + a mutex. Split-lock zenoh transport requires it
    /// (`nros-platform-config` refuses `split_lock` without it). It used to
    /// drive the C defines ~~`NROS_FEATURE_THREADS`~~ /
    /// ~~`NROS_PLATFORM_HAS_MUTEX`~~, retired with nros-c's legacy `platform.h`
    /// (243.5).
    #[serde(default)]
    pub threads: bool,
    /// RFC-0140 D10 (phase-581 W15) — the image runs as a process with an
    /// environment it reads (a Linux process with a C library, or a NuttX
    /// one): `ROS_DOMAIN_ID` and every other RESPECT `env` row act there.
    /// `false` on a board with none, where `nros build` notes a set variable
    /// instead. Absent, it is inferred from the platform
    /// ([`BoardDescriptor::has_process_env`]).
    #[serde(default)]
    pub process_env: Option<bool>,
}

/// `[board.memory]` — what the board has for an image, in bytes (RFC-0135
/// D8). Each figure is the capacity an image may use: flash for its code,
/// constants and initial data; RAM for its data, zeroed data, heap and stacks.
/// A figure left out is unknown, and nothing is compared against it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardMemory {
    /// Flash (or the code memory a loader places the image in), in bytes.
    #[serde(default)]
    pub flash: Option<u64>,
    /// RAM, in bytes.
    #[serde(default)]
    pub ram: Option<u64>,
}

/// `[board.sdk]` — where a vendor SDK the board needs is found (RFC-0135
/// D8). The board package names the environment variable; the user sets it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardSdk {
    /// The environment variable that holds the SDK's root directory
    /// (`ACME_SDK_ROOT`).
    #[serde(default)]
    pub root_env: Option<String>,
}

impl BoardCapabilities {
    /// Conservative defaults inferred from the platform when a board omits the
    /// `[board.capabilities]` block (migration path; a lint flags reliance on
    /// inference). RTOS + hosted platforms have a heap/threads; generic
    /// bare-metal does not (it must opt in — the #38 lesson). Atomics are
    /// assumed everywhere (every supported target provides them today).
    fn inferred(platform: PlatformKind) -> Self {
        use PlatformKind::*;
        match platform {
            Posix | Freertos | Nuttx | Zephyr | ThreadxLinux | ThreadxRiscv64 | Chibios => {
                BoardCapabilities {
                    heap: true,
                    atomics: true,
                    threads: true,
                    process_env: None,
                }
            }
            // Generic bare-metal: no heap by default (opt in via board.toml).
            BareMetal | Stm32 => BoardCapabilities {
                heap: false,
                atomics: true,
                threads: false,
                process_env: None,
            },
        }
    }
}

/// One board profile. Mirrors the old hardcoded ~~`PlatformProfile`~~ +
/// `BoardEntry`, but every field is owned data read from `nros-board.toml`.
/// RFC-0049 promised this: "Unknown keys fail loud with the valid-key list
/// (`deny_unknown_fields`, the RFC-0033 precedent)" (RFC-0049 §"Schema"). It
/// shipped without it, so a typo'd board key was silently ignored by this
/// reader AND by `BoardKnobsFile`, which `#[serde(flatten)]`s the remainder
/// into a discarded `_rest`. A board descriptor is a hardware SSoT read by
/// four different consumers; a key nobody reads reads exactly like a key that
/// works.
///
/// `priority_plan` below is the reason this could not simply be switched on:
/// six boards declare `[board.priority_plan]` and no field modelled it, so a
/// naive `deny_unknown_fields` would have rejected every one of them.
/// `[board.sched]`: what the schedule derivation needs to know about the
/// board's processors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardSched {
    /// The cores in the SMP domain ONE image's kernel schedules: not the
    /// chip's total. A lockstep pair is one core, and cores another image
    /// runs on (an AMP split) are not this image's. The image's own build
    /// configuration may use fewer, and wins when it does; one stating more
    /// is a finding. Absent: not stated, and the analysis says the count is
    /// assumed. `"host"`: the host board only (GitHub #6307), whose machine
    /// decides the count, so no response bound on its images is a guarantee.
    pub cores: Option<CoreCount>,
    // GitHub #7058.
    /// How many priorities the board's kernel has: `configMAX_PRIORITIES` on
    /// FreeRTOS, `TX_MAX_PRIORITIES` on ThreadX. A sched task priority past
    /// it stops the build. Absent: not stated, and one past the count
    /// nano-ros's own boards configure is a warning. The other kernels do not
    /// take their count from the board, so they ignore it.
    pub priorities: Option<std::num::NonZeroU16>,
}

// GitHub #6307.
/// `[board.sched] cores`: a count, or `"host"` on the host board, whose
/// machine decides it (manager ruling 2026-12-23: a host build is not a
/// real-time target, so it gets one note, not the unstated-count gap).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreCount {
    /// The cores one image's kernel schedules.
    Count(std::num::NonZeroU16),
    /// The machine the image runs on decides it.
    Host,
}

impl CoreCount {
    /// The count, when one is stated.
    #[must_use]
    pub fn count(self) -> Option<u16> {
        match self {
            Self::Count(n) => Some(n.get()),
            Self::Host => None,
        }
    }
}

impl<'de> Deserialize<'de> for CoreCount {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Count(std::num::NonZeroU16),
            Word(String),
        }
        match Raw::deserialize(d)? {
            Raw::Count(n) => Ok(Self::Count(n)),
            Raw::Word(w) if w == "host" => Ok(Self::Host),
            Raw::Word(w) => Err(serde::de::Error::custom(format!(
                "`cores = \"{w}\"` is neither a positive count nor \"host\""
            ))),
        }
    }
}

/// The host board's name: the only board that may state `cores = "host"`.
pub const HOST_BOARD: &str = "linux";

// GitHub #6307 -- manager ruling 2026-12-23.
/// Refuse `cores = "host"` on any board but the host board: only its machine
/// decides its core count. Every loader calls this, so no road admits one.
fn check_host_cores(b: &BoardDescriptor, descriptor: &Path) -> Result<(), BoardLoadError> {
    if b.sched.and_then(|s| s.cores) == Some(CoreCount::Host)
        && !b.names.iter().any(|n| n == HOST_BOARD)
    {
        return Err(BoardLoadError::HostCoresOffHost {
            descriptor: descriptor.to_path_buf(),
            board: b.names.first().cloned().unwrap_or_default(),
        });
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardDescriptor {
    /// Board name + accepted aliases (the values a user passes as `board`).
    pub names: Vec<String>,
    /// The board id to hand `west build -b`, when it differs from the name the
    /// image authored.
    ///
    /// `[image.*] board` is BOTH the catalog lookup key and, for a Zephyr
    /// image, the string west receives — so a descriptor answering to
    /// `["my-board", "qemu_cortex_m3"]` and an image authored as
    /// `board = "my-board"` reached `west build -b my-board`, which west has
    /// never heard of. The in-tree descriptors hide it by convention: their
    /// name lists carry the Zephyr spelling and the examples author THAT one.
    ///
    /// A workspace-local board makes the convention hard to keep — the natural
    /// name for a package is the friendly one — so the descriptor can say
    /// which of its names west uses. Absent, the authored string is passed
    /// through, which is what every existing descriptor relies on.
    #[serde(default)]
    pub west_board: Option<String>,
    /// The cmake BOARD MODULE this board builds with —
    /// `cmake/board/nano-ros-board-<cmake_module>.cmake` (phase-484 W4d).
    ///
    /// Same shape as `west_board`: the module stem is a third vocabulary, and
    /// the authored `[image.*] board` used to reach cmake as the module name
    /// verbatim, so an image naming the board by any OTHER of its aliases
    /// (`freertos` for the mps2-an385 FreeRTOS board) configured against a
    /// module file that does not exist. The descriptor now says which module
    /// is its own; `check-board-cmake-module` holds every module file claimed
    /// by exactly one board and every claim backed by a file. Absent for a
    /// board no cmake road builds.
    #[serde(default)]
    pub cmake_module: Option<String>,
    /// The built-in platform FAMILY this board builds as. For an out-of-tree
    /// platform it is the family that platform's `inherits` chain reaches
    /// (issue 2310); [`Self::platform_name`] keeps the name the board wrote.
    pub platform: PlatformKind,
    /// The platform name the board authored, when it is not a built-in kind:
    /// an out-of-tree platform resolved to [`Self::platform`] through its
    /// `nros-platform.toml` `inherits` chain (issue 2310, user ruling
    /// 2026-11-12). `None` for every built-in platform.
    ///
    /// DERIVED, never authored: the loader writes it, and a descriptor that
    /// states it is refused.
    #[serde(default)]
    pub platform_name: Option<String>,
    /// rustc target triple this board pins, if any (`None` → take from plan).
    #[serde(default)]
    pub target: Option<String>,
    pub toolchain: Toolchain,
    /// The `nros/<feature>` selected (e.g. `platform-posix`).
    ///
    /// DERIVED from `platform` when omitted — see
    /// [`PlatformKind::platform_feature`]. A stated value that disagrees with
    /// the derivation is refused by `check-derived-descriptor-fields`.
    #[serde(default)]
    pub platform_feature: String,
    /// Extra local default-feature aliases beyond `nros/<feature>`.
    #[serde(default)]
    pub local_aliases: Vec<String>,
    /// DERIVED from `platform` when omitted — see [`PlatformKind::link_kind`].
    ///
    /// `Option` rather than a serde default, because the default is the
    /// PLATFORM's and serde cannot see a sibling field. `link_kind()` below is
    /// the accessor; the raw field is never read directly.
    #[serde(default, rename = "link_kind")]
    pub link_kind_stated: Option<LinkKind>,
    pub entry_kind: EntryKind,
    /// RFC-0111 D2 (phase-562 W1) -- the entry frameworks this board can boot,
    /// first = the default an image gets when it names none. Absent reads as
    /// `["owned-spin"]` ([`Self::bootable_frameworks`]), so a single-framework
    /// board states nothing. Tier 1 names only (RFC-0112 D5).
    #[serde(default)]
    pub frameworks: Vec<String>,
    /// RFC-0111 D3 -- the board ZST an image needs, per framework, when it is
    /// not the board's single type: `entry_types = { owned-spin = "Mps2An385",
    /// rtic = "RticMps2An385" }`. Empty for a board with one entry type.
    #[serde(default)]
    pub entry_types: std::collections::BTreeMap<String, String>,
    /// GitHub #7640 -- the image-chosen entry shapes this board boots
    /// (`nros_orchestration_ir::IMAGE_ENTRY_SHAPES`), e.g. `["start-stop"]`.
    /// Absent: none, and an image choosing one is refused.
    #[serde(default)]
    pub entry_shapes: Vec<String>,
    /// phase-351 W4 — the network stacks this board can actually be built with,
    /// in preference order; the first is the default when a deploy names none.
    ///
    /// A FACT of the board, not a menu: every vendor has already welded its
    /// choice, and the pairing has a validity domain (NetX Duo ships a port
    /// table of 24 arches against ThreadX's 47, so a ThreadX arch with no NetX
    /// counterpart cannot be paired at all). Empty means "this board makes no
    /// stack choice" — the RTOS or the host owns it and a deploy must not try
    /// to select one.
    #[serde(default)]
    pub supported_netstacks: Vec<String>,
    /// esp-hal / stm32 chip feature; `None` for non-chip platforms.
    #[serde(default)]
    pub chip: Option<String>,
    /// Board crate to depend on; `None` for crate-less host boards
    /// (posix / zephyr) that pull static or `nros-platform-cffi` deps.
    #[serde(default)]
    pub board_crate: Option<String>,
    /// Board-crate path, relative to the board DEFINITION's own directory, and
    /// that directory when omitted (RFC-0135 D2): the same meaning whichever
    /// root found the definition, because ours and a user's board differ only
    /// in that (RFC-0064 D1). The catalog resolves it when it reads the
    /// definition, to a nano-ros-root-relative path for an in-tree board and
    /// an absolute one for a board package found elsewhere, so every consumer
    /// joins it to the nano-ros root as before. Every in-tree definition that
    /// names a `board_crate` sits in that crate's directory, so the default
    /// resolves each exactly as the old `packages/boards/<board_crate>` did.
    #[serde(default)]
    pub crate_path: Option<String>,
    /// Extra features to enable on the board crate dependency.
    #[serde(default)]
    pub board_features: Vec<String>,
    /// Phase 252 — the capability-axis features this board crate forwards to its
    /// backend (e.g. `["safety-e2e"]` → the board's `safety-e2e = ["nros-rmw-zenoh?/safety-e2e"]`).
    /// A declared `[safety]` axis lowers to the board feature only when the board
    /// Verbatim `.cargo/config.toml` body, with `${workspace}` placeholders for
    /// any layout path. `None` for boards that need no config (posix/zephyr/…).
    ///
    /// `${board_dir}` names the board package's own directory (RFC-0135 D2):
    /// a board package outside nano-ros has its config dir and linker script
    /// beside its definition, which `${workspace}` (the nano-ros tree) cannot
    /// reach. It is resolved when the catalog reads the definition, to an
    /// absolute path, so every consumer of this text sees it resolved.
    ///
    /// `${env:NAME}` names an environment variable the user sets, such as the
    /// root of a vendor SDK they installed (#6044). It is NOT resolved here:
    /// `builder::cargo_config::render` resolves it when an image's cargo
    /// settings are written, and refuses an unset variable by name, so a host
    /// without the SDK can still load and list the board. A project's site
    /// config (`[board_config.<board>]`) spells the same thing `{env:NAME}`;
    /// each file keeps its own spelling.
    #[serde(default)]
    pub cargo_config: Option<String>,
    /// Generated entry-point pieces; `None` for hosted boards that emit the
    /// default `fn main` shape.
    #[serde(default)]
    pub entry: Option<BoardEntry>,
    /// Disambiguate two descriptors sharing a `names` entry by requiring this
    /// substring in the requested target.
    ///
    /// RFC-0064 R5 D6 renamed this from `target_contains`, because it is NOT a
    /// property of the board: it is a rule for telling two ROWS apart when they
    /// claim the same name (`threadx` is claimed by both `threadx-linux` and
    /// `rv-virt-threadx`, and only the target says which you meant). A
    /// board that shares no name with another needs none, and a reader who took
    /// it for a board fact would expect it to mean something on its own.
    ///
    /// The old spelling is a serde alias rather than a hard rename: an
    /// out-of-tree board descriptor is a user's file, and breaking it to
    /// improve a name in our tree is a cost we impose and do not pay.
    #[serde(default, alias = "target_contains")]
    pub disambiguate_by_target: Option<String>,
    /// Declared board capabilities (heap/atomics/threads). `None` → inferred from
    /// `platform` via `capabilities()` during the 241.C migration.
    #[serde(default)]
    pub capabilities: Option<BoardCapabilities>,
    /// `[board.memory]` — the board's memory budget, in bytes (RFC-0135 D8).
    /// `None`: the board states none, so nothing is compared against it and a
    /// size report prints absolute numbers.
    #[serde(default)]
    pub memory: Option<BoardMemory>,
    /// `[board.sdk]` — a vendor SDK the board builds against and does not
    /// ship (RFC-0135 D8). `None`: the board needs none.
    #[serde(default)]
    pub sdk: Option<BoardSdk>,
    /// CMake cross-compile facts for `nros setup`'s CMakePreset emission
    /// (RFC-0048 §6 / phase-287 W5). `None` for host boards (posix) that need no
    /// toolchain file — their preset carries only `nano_ros_ROOT`.
    #[serde(default)]
    pub cmake: Option<BoardCmake>,
    /// `[board.c]` -- include directories and defines every C build of this
    /// board's images needs to read its RTOS and vendor headers (#6046). A
    /// vendor kernel's `portmacro.h` / `FreeRTOSConfig.h` can reach into the
    /// vendor SDK and pick a per-core file by define, and nothing else on
    /// the board states that. `None`: the board needs none.
    #[serde(default)]
    pub c: Option<BoardC>,
    /// `[board.linux]` -- what a cross Linux board's DYNAMIC image needs
    /// (RFC-0144 D2). `None`: the board builds static images only, and an
    /// image stating `link` is refused on it.
    #[serde(default)]
    pub linux: Option<BoardLinux>,
    /// `[board.zephyr]` — what a Zephyr build needs to know about this board.
    ///
    /// RFC-0064 R5 D3. Before this block the same facts had two homes and
    /// neither was the descriptor: `fvp-aemv8r-smp` kept them in a private
    /// `board.cmake` (14 `NROS_BOARD_*` variables), and `qemu_cortex_a53` kept
    /// them nowhere at all — an inline `board = "…"` string in
    /// `examples/fixtures.toml` plus a `.conf` copied into every example leaf
    /// that wanted it.
    #[serde(default)]
    pub zephyr: Option<BoardZephyr>,
    /// `[board.nuttx]` — NuttX's own id for this board (issue 1652).
    #[serde(default)]
    pub nuttx: Option<BoardNuttx>,
    /// `[board.platformio]` — PlatformIO's own id for this board (issue 1652).
    #[serde(default)]
    pub platformio: Option<BoardPlatformio>,
    /// `[board.provisioning]` — what `nros setup board` must fetch first.
    ///
    /// RFC-0064 R5 D3. Only meaningful for a board a downstream consumer
    /// provisions into its OWN Zephyr workspace, which is why it is separate
    /// from `[board.zephyr]`: the build facts are needed by every consumer, the
    /// provisioning facts only by one that does not inherit nano-ros's tree.
    #[serde(default)]
    pub provisioning: Option<BoardProvisioning>,
    /// phase-341 W2 — the `nros-board.toml` this descriptor was read from,
    /// workspace-relative. Set by [`BoardCatalog::load`], `None` for
    /// in-memory descriptors. Recorded rather than derived from
    /// `crate_path_rel()`: a generated projection of `cargo_config` names its
    /// SSoT in the DO-NOT-EDIT header, and a header that names the wrong file
    /// sends the next reader to edit the wrong descriptor.
    #[serde(skip)]
    pub source: Option<String>,
    /// Which board root the descriptor was found in, as `nros board list`
    /// names it: `in-tree`, an `$NROS_EXTRA_BOARD_PATH` root's path, or
    /// `workspace` (one of the workspace's own packages). Set by the
    /// catalog's loader; `None` for a descriptor built in memory.
    #[serde(skip)]
    pub root: Option<String>,
    /// `[board.priority_plan]` — ACKNOWLEDGED here, interpreted elsewhere.
    ///
    /// The sched task/transport priority plan (RFC-0049; `linux/nros-board.toml`
    /// declares `reserved.transport = [90, 99]` for zenoh-pico's read and
    /// lease tasks) is consumed by `check-sched-task-priority-plan` and by
    /// `nros-platform-config`, not by this reader. It is modelled as an opaque
    /// value ON PURPOSE: `deny_unknown_fields` above must not mean "every
    /// consumer's schema is restated here", which would make this struct the
    /// union of four readers and guarantee drift. Declaring it says "this key
    /// is real and someone else owns it"; omitting it would have said "typo".
    #[serde(default)]
    pub priority_plan: Option<toml::Value>,
    /// `[board.rx]` — phase-462 W6c (RFC-0074): the board's MEASURED per-frame
    /// receive cost `c` (and the optional gap floor). A fact, not a knob: no
    /// compiler reads it. It enters the zenoh read-task budget derivation
    /// (`REST = burst x (10^6/rate_hz - c)`) and the two resolve-time checks
    /// on a declared subscriber `arrival_curve` —
    /// [`crate::entity_inventory::check_rx_arrival`]. Absent: `c = 0`, nothing
    /// checked, and the image is byte-identical to before the table existed.
    #[serde(default)]
    pub rx: Option<crate::entity_inventory::RxFrameCost>,
    /// `[board.sched]` -- the board's scheduling facts. Absent: none stated.
    #[serde(default)]
    pub sched: Option<BoardSched>,
    /// `[board.run]` — how the board's image is launched when it is not
    /// flashed: an emulator, or the host itself (RFC-0118 D1/D4, phase-528
    /// W2). The ONE place a launch is stated; the build's printed next step,
    /// the generated cargo settings' `runner` and the support registry's
    /// `emulator` are all read from it. Absent for real silicon with no twin.
    #[serde(default)]
    pub run: Option<BoardRun>,
    /// `[board.console]` — where the image's console bytes come out
    /// (RFC-0118 D1). Absent: not stated yet; nothing defaults it. `kind` is
    /// required here; an image's `[image.<id>.console]` overrides it.
    #[serde(default)]
    pub console: Option<ConsoleTable>,
    /// `[board.flash]` — how real silicon is programmed (RFC-0118 D4/D5,
    /// phase-529 W1): a flasher `method` (or a `command` template), its
    /// `chip`, and the `prepare` steps before it. Present only where the
    /// board's flash method is a stated fact; Zephyr's own flash runner
    /// (`runners.yaml`) is not restated, the `west` method reads it.
    ///
    /// A board may state both this and `[board.run]`: RFC-0118 D1's "exactly
    /// one launcher or flasher" is per TARGET, and a board with an emulator
    /// twin is two targets — `nros run` picks the twin, `nros flash` the
    /// silicon (the Nucleo-F767ZI's Renode twin is the in-tree case).
    #[serde(default)]
    pub flash: Option<FlashTable>,
}

pub use nros_orchestration_ir::target_exec::{
    BoardRun, BoardRunQemu, BoardRunRenode, CommandTemplate, ConsoleKind, ConsoleTable,
    EMULATOR_KINDS, FlashTable, PrepareStep, UsbId, WaitFor,
};

/// Refusal for a launch string in the retired places (phase-528 W2;
/// RFC-0118 D4).
const RETIRED_RUNNER: &str = "a board's launch is stated in `[board.run]` (`emulator = \
     \"qemu:<machine>\"`, or `host = true`) and its runner table (`[board.run.qemu]`: \
     `system`, `cpu`, `machine`, `icount`, `semihosting`, `nic_model`), with the console in \
     `[board.console]`. `nros build` renders the cargo `runner` \
     from them";

/// `[board.zephyr]` — the Zephyr facts, and only the ones no convention gives.
///
/// RFC-0064 R5 D3 + D6. What is DERIVED and therefore absent here:
///
/// * `prj.conf` — the file beside the descriptor, if it exists.
/// * `boards/<west_board with `/` and `@` replaced by `_`>.{conf,overlay}` —
///   the per-board Kconfig fragment and DTS overlay. `board.cmake` stated this
///   rule in a comment and then hand-wrote both paths anyway.
/// * `zephyr-rust-support/` — the Kconfig module that enables `RUST_SUPPORTED`
///   for this board's arch. Present-if-exists, and its whole body is
///   `default y if BOARD_<UPPER(first segment of west_board)>`, so
///   `nros board cmake-vars` GENERATES it rather than a board author writing
///   three lines of Kconfig per board.
/// * `requires_rust` — `!rust_targets.is_empty()`.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardZephyr {
    /// Zephyr `BOARD` string, hwv2 `<board>/<soc>/<variant>` form.
    ///
    /// The one irreducible fact. It is also what `names` was once used to
    /// smuggle: the `zephyr` descriptor declared
    /// `names = ["zephyr", "native_sim/native/64"]`, a real name beside a
    /// Zephyr id, until issue 1519 moved the id here.
    pub west_board: String,
    /// Zephyr-SDK toolchain ABI target (`aarch64-zephyr-elf`). `None` for a
    /// board built with the SDK's default for its arch.
    #[serde(default)]
    pub sdk_abi: Option<String>,
    /// Default RMW backend. A consumer overrides with `-DNROS_RMW=<rmw>`.
    #[serde(default)]
    pub default_rmw: Option<String>,
    /// Default transport (`ethernet`, `serial`, …).
    #[serde(default)]
    pub default_transport: Option<String>,
    /// The rustup triple a RUST image for this board compiles for. Issue 2151:
    /// zephyr-lang-rust picks it from the Zephyr board at build time, so the
    /// board had no `target` and nothing installed it. Distinct from the C
    /// lane's triple: on native_sim a C image's runtime compiles for the host,
    /// a Rust image's for `x86_64-unknown-none`. `None`: Rust images are not
    /// supported on this board, or need no extra target. `{host_arch}` stands
    /// for the build host's architecture, because zephyr-lang-rust maps a
    /// native_sim board by the build host's processor; read it through
    /// [`BoardZephyr::rust_target_for_host`].
    #[serde(default)]
    pub rust_target: Option<String>,
    /// `nros-sdk-index.toml` `[prereq.*]` keys a Rust image for this board needs
    /// on the host beyond what a C image does. zephyr-lang-rust runs bindgen
    /// over Zephyr's headers, so it needs `clang` (for its builtin headers) and
    /// `libclang-dev` (the library bindgen loads); issue 2151.
    #[serde(default)]
    pub rust_prereqs: Vec<String>,
    /// rustup components a Rust image for this board needs on the toolchain
    /// it builds with. zephyr-lang-rust adds `cargo clippy -D warnings` to the
    /// `ALL` target of every Rust app, so a toolchain without `clippy` fails
    /// the build after the library compiled (issue 2151).
    #[serde(default)]
    pub rust_components: Vec<String>,
    /// Zephyr snippets every image on this board is built with, by NAME
    /// (issue 2157). `nros ws leaf-system` reports them and the module hook
    /// appends them to `SNIPPET`, so `nros build`, the fixture lane and a bare
    /// `west build` of a `system.toml` application all get the same ones.
    ///
    /// A name, never a path: Zephyr resolves it through every module's
    /// snippet root (`zephyr/module.yml`), so a board package outside this checkout (a workspace
    /// package, `$NROS_EXTRA_BOARD_PATH`) reaches `nros-nsos` without knowing
    /// where nano-ros is. The native_sim network (NSOS) is the case: one
    /// line-agnostic snippet instead of a conf file copied into every leaf.
    #[serde(default)]
    pub snippets: Vec<String>,
    /// The Zephyr west lines (`3.7`, `4.4`) this board builds on (issue 2804).
    /// STATED, never derived: the index's `[zephyr_module.*] needed_by` mixes
    /// a board's HAL (needed on every line the board is on) with per-line
    /// components (tinycrypt on 3.7 only, cmsis_6 on 4.4 only), so no rule over
    /// it can say which lines a board is on. The fixture build skips a leaf
    /// for a board off the run's line, and the test lane deselects it
    /// (`[SKIPPED:lane]`) before any probe. `check-zephyr-board-lines` refuses a
    /// Zephyr board that leaves it empty, so a new board cannot silently
    /// default to every line.
    #[serde(default)]
    pub lines: Vec<String>,
    /// Zephyr modules every image on this board needs beyond nano-ros's own,
    /// each holding a `zephyr/module.yml` (issue 3051). `nros build` appends
    /// them to the `ZEPHYR_EXTRA_MODULES` it passes, so a board whose HAL the
    /// workspace manifest does not list (nano-ros's left `hal_nxp`) states it
    /// once instead of every image restating the nano-ros module by hand in
    /// `cmake_args`. A module that is not there is refused, naming it, never
    /// dropped. See [`BoardZephyrModule`] for the two ways to name one.
    #[serde(default)]
    pub modules: Vec<BoardZephyrModule>,
}

/// One `[board.zephyr] modules` entry.
//
// Issue 3089 (user ruling 2026-12-02, D1): an out-of-tree board names a module
// the west workspace does not hold by path, so the ONE carrier stays
// `ZEPHYR_EXTRA_MODULES` and a raw `-DZEPHYR_EXTRA_MODULES` in `cmake_args`
// stays refused.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum BoardZephyrModule {
    /// A directory relative to the west workspace (`"modules/hal/nxp"`): a
    /// project the workspace's manifest fetches.
    Workspace(String),
    /// `{ path = "…" }`: a directory relative to the board descriptor's own
    /// directory (or absolute), for a module the workspace does not hold, such
    /// as a HAL an out-of-tree board carries. Resolved to an absolute path
    /// when the descriptor loads.
    Path(BoardZephyrModulePath),
}

/// The `{ path = "…" }` form of a [`BoardZephyrModule`].
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardZephyrModulePath {
    pub path: String,
}

impl BoardZephyr {
    /// [`Self::rust_target`] with `{host_arch}` replaced by this host's
    /// architecture (`x86_64`, `aarch64`).
    #[must_use]
    pub fn rust_target_for_host(&self) -> Option<String> {
        self.rust_target
            .as_deref()
            .map(|t| t.replace("{host_arch}", std::env::consts::ARCH))
    }
}

/// `[board.nuttx]` — the NuttX ecosystem's own name for this board.
///
/// Issue 1652, on issue 1519's precedent: a framework's board string sat in
/// `names` beside nano-ros's names, where nothing could tell an alias from a
/// framework id, so an `[image.*] board` could author it. Here it is a typed
/// fact. It still RESOLVES (a `[deploy.*].board` carries the downstream id,
/// issue 0606) and is still refused on an image
/// ([`crate::orchestration::image::refuse_framework_board`]).
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardNuttx {
    /// The NuttX board-plus-config string a downstream deploy names
    /// (`qemu-armv7a-nsh` — board PLUS config, so distinct from the board id).
    pub board_config: String,
}

/// `[board.platformio]` — the PlatformIO ecosystem's own name for this board.
///
/// Issue 1652; same shape and rules as [`BoardNuttx`].
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardPlatformio {
    /// The PlatformIO `board = …` id (`esp32dev`).
    pub board: String,
}

/// `[board.provisioning]` — what a downstream consumer's Zephyr tree needs.
///
/// RFC-0064 R5 D3. Drives `nros setup board <name> --zephyr-workspace <dir>`.
/// An `import:false` consumer does not inherit nano-ros's toolchain
/// provisioning, so the board package is the single source for what its tree
/// must gain before it can build.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct BoardProvisioning {
    /// Zephyr support line — selects `scripts/zephyr/patches/<line>.sh`.
    #[serde(default)]
    pub zephyr_line: Option<String>,
    /// rustup target triples the board's Zephyr build compiles for. Empty
    /// means the board needs no Rust, which is also how `requires_rust` is
    /// derived — one fact, stated once.
    #[serde(default)]
    pub rust_targets: Vec<String>,
    /// `nros-sdk-index.toml` `[source.*]` name for the board's RMW source tree.
    #[serde(default)]
    pub rmw_source: Option<String>,
    /// `nros-sdk-index.toml` packages this board needs, by index name.
    ///
    /// Named `gated` until 2026-09-06. A field named for a POLICY invites
    /// mistakes; this one names the index, and whether an entry can be
    /// fetched is the index's own business (`[tool.*]` can, `[gated.*]` cannot).
    /// No in-tree board lists one since issue 2802: its one user, the Arm FVP,
    /// is user-provided and no index package.
    ///
    /// `gated` stays as a serde alias: an out-of-tree board descriptor is a
    /// user's file.
    #[serde(default, alias = "gated")]
    pub tools: Vec<String>,
}

/// `[board.cmake]` — CMake toolchain facts for the ament-shape preset flow.
/// Deliberately minimal: only the board-intrinsic toolchain file. The SDK
/// directory cache-vars (`NUTTX_DIR`, `THREADX_DIR`, …) are NOT restated here —
/// the platform CMake modules default them from their own on-disk location, and
/// the store compiler bin flows onto the preset's `environment.PATH` from the
/// provision result. No `${…}` templating (RFC-0048 §6, shape C′).
#[derive(Debug, Clone, Deserialize)]
pub struct BoardCmake {
    /// Repo-relative path to the CMake toolchain file, e.g.
    /// `cmake/toolchain/armv7a-nuttx-eabihf.cmake`. `nros setup` resolves it against
    /// the repo root and emits it as the preset's `toolchainFile`.
    pub toolchain_file: String,
}

/// `[board.c]` (#6046) -- what a C compile needs to read this board's RTOS
/// and vendor headers. `nros dev image board-facts` delivers it, followed by a
/// project's own `[board_config.<board>]` `include_dirs` / `defines`, to the
/// image's CMake targets (`nros_board_c_flags`, on the kernel's config
/// interface) and to every cc-rs build (`nros_cc_flags::board_c_flags`), so
/// the board states it once and both halves of an image read the same headers
/// the same way.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardC {
    /// Include directories, in order. `${board_dir}` names the board
    /// package's directory and `${env:NAME}` a variable the user sets (a
    /// vendor SDK they installed); an unset variable stops the build.
    #[serde(default)]
    pub include_dirs: Vec<String>,
    /// Preprocessor defines, `NAME` or `NAME=VALUE`, e.g. `BUILD_MCU2_0`. A
    /// value holding `;` reaches cc-rs and is refused on the cmake road,
    /// whose board-facts rows are a cmake list (issue 2200).
    #[serde(default)]
    pub defines: Vec<String>,
}

/// `[board.linux]` -- a cross Linux board's facts for an image stating
/// `link = "dynamic"` (RFC-0144 D2). A board with this table is one whose
/// images state a link mode; static stays the default.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BoardLinux {
    /// The device's dynamic loader, e.g. `/lib/ld-musl-aarch64.so.1`: the
    /// program interpreter a dynamic image names. The one place it is
    /// spelled; both roads read it from here.
    pub dynamic_loader: String,
    /// The `[provided.<name>]` resource a dynamic image links against: the
    /// device's userland from its vendor SDK (RFC-0144 D3).
    pub sysroot: String,
    /// The `[target.<triple>]` table a dynamic image's cargo settings use in
    /// place of `cargo_config`'s. `${zig_link}` names the link driver the
    /// settings writer generates for zig, and `${sysroot}` the located
    /// [`Self::sysroot`]. The loader is added to its
    /// `rustflags` from [`Self::dynamic_loader`], never written here.
    pub dynamic_cargo_config: String,
}

/// phase-351 W4 — why a `[board_config.<board>].netstack` was refused.
///
/// Both arms name what IS available, because the whole point of declaring the
/// domain is that a user who picked outside it can see the edge.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum NetstackError {
    #[error(
        "board `{board}` does not support netstack `{requested}` — it supports: {}",
        supported.join(", ")
    )]
    Unsupported {
        board: String,
        requested: String,
        supported: Vec<String>,
    },
    #[error(
        "board `{board}` declares no `supported_netstacks`, so `netstack = \"{requested}\"` \
         selects nothing: this board's RTOS (or its host) owns the stack. Drop the key."
    )]
    BoardSelectsNone { board: String, requested: String },
}

impl BoardDescriptor {
    /// Fill in what a convention produces, for fields the descriptor left out.
    ///
    /// RFC-0064 R5 D6. Each rule below was MEASURED across the twelve
    /// `[[board]]` rows in the tree before being made a default, and each one
    /// keeps its override: a model that cannot be escaped is worse than none
    /// (RFC-0064's customization ladder, rung 3).
    ///
    /// Deliberately NOT here, and worth recording because an earlier draft of
    /// R5 said otherwise:
    ///
    /// * **`entry_kind` is not derivable from `platform`.** The draft claimed
    ///   "hosted platform → `hosted-main`, zephyr → `zephyr-staticlib`, else
    ///   `board-run`, zero exceptions". Measured: `freertos-posix` and
    ///   `mps2-an385-freertos` are BOTH `platform = "freertos"` and their
    ///   `entry_kind` values are `hosted-main` and `board-run`. Whether a port
    ///   is hosted is a fact no field in this tree carries, so the derivation
    ///   would need a new one — which is not a simplification.
    /// * **`crate_path` and `board_features` are not dead.** No in-tree
    ///   descriptor authors either, but `builder/entry.rs` reads both, so they
    ///   are an out-of-tree extension point with no in-tree user rather than
    ///   fields to delete.
    ///
    ///   And `board_features` is not the only source of them any more
    ///   (phase-470 W5.b2): `cmd::build` adds whatever
    ///   [`crate::builder::entry::schedule_board_features`] derives from the
    ///   IMAGE's resolved schedule, on top of whatever the descriptor states.
    ///   Those two could not be one field — `sched_tasks` is true of an image whose
    ///   bringup declares them and false of its sibling on the same board, and
    ///   this struct is per-BOARD.
    fn apply_conventions(&mut self) {
        // Platform facts first: `local_aliases` below defaults to the feature,
        // so it has to be filled in before that reads it.
        if self.platform_feature.is_empty() {
            self.platform_feature = self.platform.platform_feature().to_string();
        }
        // `local_aliases` defaults to the platform feature. 8 of 10 stated
        // exactly that; the one real override
        // (`platform-threadx-riscv64`) still says so and still wins.
        if self.local_aliases.is_empty() && !self.platform_feature.is_empty() {
            self.local_aliases = vec![self.platform_feature.clone()];
        }
        if let Some(entry) = self.entry.as_mut() {
            // `crate_name` is `snake_case(board_crate)` in 7 of 7 boards that
            // state one — a mechanical transform of a field one line above it.
            if entry.crate_name.is_empty()
                && let Some(board_crate) = self.board_crate.as_deref()
            {
                entry.crate_name = board_crate.replace('-', "_");
            }
            // 4 of 7 signatures are this exact string. The three that differ
            // are real (an ~~`esp_hal::main`~~ attribute (retired esp32), a `cortex-m-rt` entry
            // macro re-exported by the board crate, a plain `fn main`), so it
            // is a default rather than a derivation.
            if entry.signature.is_empty() {
                entry.signature = "#[unsafe(no_mangle)]\nextern \"C\" fn main() -> !".to_string();
            }
        }
    }

    /// How this board's images are linked — its own answer, or its platform's.
    pub fn link_kind(&self) -> LinkKind {
        self.link_kind_stated
            .unwrap_or_else(|| self.platform.link_kind())
    }

    /// Is this board's image linked by its CMake toolchain, never by rustc
    /// (`link_kind = "cmake"`)? The one reader of that fact: the driver choice
    /// and the cargo leaf's refusal both ask here.
    #[must_use]
    pub fn cmake_links_image(&self) -> bool {
        match self.link_kind() {
            LinkKind::Cmake => true,
            LinkKind::None | LinkKind::NuttxStaging => false,
        }
    }

    /// Does this board answer to `key`?
    ///
    /// Its declared `names`, its `cmake_module` (its setup key, phase-517 W2),
    /// plus its Zephyr board id when it has one. The
    /// second is a DERIVATION, not a second place to write a name: a Zephyr
    /// build is configured with `BOARD=<id>`, so an id has to resolve, and
    /// before RFC-0064 R5 the id was smuggled into `names` instead — the
    /// `zephyr` descriptor read `names = ["zephyr", "native_sim/native/64"]`
    /// until issue 1519.
    ///
    /// Answering to a framework id is not the same as an IMAGE being allowed
    /// to author it: a `[deploy.*].board` carries the downstream ecosystem's
    /// id (issue 0606), an `[image.*] board` never does
    /// ([`crate::orchestration::image::refuse_framework_board`]).
    ///
    /// It also replaces what ~~`attach_bundle_aliases`~~ used to do by reading a
    /// bundle's `board.cmake` and pushing its `NROS_BOARD_ZEPHYR_ID` onto
    /// ANOTHER board's descriptor as an alias. That file is gone; this is the
    /// same capability, taken from the board's own descriptor.
    pub fn answers_to(&self, key: &str) -> bool {
        // phase-484 W4 (RFC-0103) — a board NAME is matched case-insensitively,
        // so `FreeRTOS` / `freertos` are one alias, not two entries to keep in
        // step. The framework ids below are the downstream ecosystem's own
        // spellings and stay exact.
        //
        // phase-517 W2 — its `cmake_module` too, which is the board's
        // `nros setup` key ([`Self::setup_key`] rule 1), so the join from an
        // image word to a setup key runs both ways. `mps2-an385-baremetal` was
        // the one key `nros setup` and `nros build --board` took and an image
        // could not name: it is that board's module and none of its `names`.
        self.names.iter().any(|n| n.eq_ignore_ascii_case(key))
            || self
                .cmake_module
                .as_deref()
                .is_some_and(|m| m.eq_ignore_ascii_case(key))
            || self.zephyr.as_ref().is_some_and(|z| z.west_board == key)
            || self.nuttx.as_ref().is_some_and(|n| n.board_config == key)
            || self.platformio.as_ref().is_some_and(|p| p.board == key)
    }

    /// The entry frameworks this board boots, in order, first = the default
    /// (RFC-0111 D2). A descriptor with no `frameworks` key boots
    /// `owned-spin` only.
    #[must_use]
    pub fn bootable_frameworks(&self) -> Vec<&str> {
        if self.frameworks.is_empty() {
            vec!["owned-spin"]
        } else {
            self.frameworks.iter().map(String::as_str).collect()
        }
    }

    /// The entry shape this board's platform imposes, if any (RFC-0112 D5,
    /// phase-562 W8). `entry_kind = "zephyr-staticlib"` IS that statement for
    /// Zephyr: Zephyr owns `main`, so the entry is a `rust_main` staticlib
    /// export, and no image chooses it.
    #[must_use]
    pub fn entry_shape(&self) -> Option<&'static str> {
        match self.entry_kind {
            EntryKind::ZephyrStaticlib => Some("zephyr"),
            EntryKind::HostedMain | EntryKind::BoardRun => None,
        }
    }

    /// The framework (or platform entry shape) an image of this board boots,
    /// through the ONE resolver, `nros_orchestration_ir::image_framework`
    /// (RFC-0111 D3). `key` is the board word the image wrote, which matters
    /// only for the transitional `rtic-mps2-an385` row
    /// (`nros_orchestration_ir::TRANSITIONAL_FRAMEWORK_KEYS`, removed when
    /// the word retires); `declared` is the image's `framework`.
    pub fn image_framework(
        &self,
        key: &str,
        declared: Option<&str>,
    ) -> Result<&'static str, String> {
        let frameworks = self.bootable_frameworks();
        let board = nros_orchestration_ir::BoardBoot::for_key(key, &frameworks, self.entry_shape());
        nros_orchestration_ir::image_framework(declared, &board)
    }

    /// The framework's OWN id for this board, when the descriptor states one:
    /// the board-agnostic [`Self::west_board`], else [`BoardZephyr::west_board`].
    ///
    /// Issue 1519 — this is the string an `[image.*] board` must NOT author
    /// (see [`crate::orchestration::image::refuse_framework_board`]). It still
    /// RESOLVES through [`Self::answers_to`], because a `[deploy.*].board`
    /// legitimately carries the downstream ecosystem's id (issue 0606).
    #[must_use]
    pub fn framework_board(&self) -> Option<&str> {
        self.zephyr_board()
            .or_else(|| self.nuttx.as_ref().map(|n| n.board_config.as_str()))
            .or_else(|| self.platformio.as_ref().map(|p| p.board.as_str()))
    }

    /// The ZEPHYR board string only — what `west build -b` may receive. Kept
    /// apart from [`Self::framework_board`], which since issue 1652 also
    /// answers NuttX's and PlatformIO's ids, so a non-Zephyr id can never
    /// reach `-b`.
    #[must_use]
    pub fn zephyr_board(&self) -> Option<&str> {
        self.west_board
            .as_deref()
            .or_else(|| self.zephyr.as_ref().map(|z| z.west_board.as_str()))
    }

    /// The string `west build -b` receives for this board, given the id the
    /// image AUTHORED.
    ///
    /// Issue 1517 — one fact, and it had two fields. [`Self::west_board`] is
    /// the board-agnostic override and NO in-tree descriptor declares it;
    /// [`BoardZephyr::west_board`] is where three of them do, and its own
    /// doc-comment calls it "the one irreducible fact". `nros build` read only
    /// the first, so `-b` fell through to the authored id — which is right
    /// exactly when the image authors a Zephyr board string, the thing
    /// [`crate::orchestration::image::ImageBlock::board`] says never to author.
    ///
    /// The authored id remains the last resort, for a descriptor that states
    /// no framework id at all. Every in-tree Zephyr descriptor states one now:
    /// issue 1519 moved the `zephyr` descriptor's `native_sim/native/64` out
    /// of `names` and into `[board.zephyr]`, and migrated the images that
    /// authored it to `board = "zephyr"` — measured, `-b` unchanged for each.
    #[must_use]
    pub fn west_build_board(&self, authored: &str) -> String {
        self.zephyr_board()
            .map_or_else(|| authored.to_string(), str::to_string)
    }

    /// Issue 2179 -- does this board package describe a Zephyr build whose
    /// `west build -b` is `west` (the BOARD the build actually received)?
    ///
    /// A board package's Zephyr facts -- its `[board.zephyr] snippets` and
    /// its `prj.conf` / `boards/*.conf` -- are facts about ITS west board
    /// ([`Self::zephyr_board`]). A harness may build an image naming one
    /// board package for another Zephyr board (the in-tree mps2/an385 rows
    /// build leaves whose images say `board = "zephyr"`, i.e. native_sim),
    /// and then those facts describe a different board: the generic board's
    /// NSOS snippet made every such mps2 configure fail at Kconfig.
    ///
    /// Compared as a Zephyr board, in either spelling (HWMv2 `mps2/an385`,
    /// the legacy `mps2_an385`), with trailing qualifiers optional:
    /// `native_sim`, `native_sim/native/64` and `native_sim_64` all build the
    /// package whose west board is `native_sim/native/64`, and `mps2/an521`
    /// does not build the one whose west board is `mps2/an385`. True for a package that states no
    /// Zephyr board (nothing to compare against) and for an empty `west`.
    #[must_use]
    pub fn builds_west_board(&self, west: &str) -> bool {
        let Some(own) = self.zephyr_board() else {
            return true;
        };
        if west.is_empty() {
            return true;
        }
        let flat = |s: &str| s.replace(['/', '@'], "_");
        let (own_flat, west_flat) = (flat(own), flat(west));
        let own_parts: Vec<&str> = own.split(['/', '@']).collect();
        let west_parts: Vec<&str> = west.split(['/', '@']).collect();
        let own_name = own_parts[0];
        let own_last = own_parts[own_parts.len() - 1];
        // Issue 2187 -- a west board may omit trailing qualifiers (Zephyr fills
        // in the defaults), or use the legacy `<name>_<last qualifier>` alias.
        // Any other `<name>_…` is a DIFFERENT board: once the mps2 package
        // states `mps2/an385`, `mps2/an521` shares its name and nothing more.
        west_flat == own_flat
            || own_parts.starts_with(&west_parts)
            || west_flat == format!("{own_name}_{own_last}")
    }

    /// Board-crate path relative to the workspace root, applying the
    /// `packages/boards/<board_crate>` default.
    pub fn crate_path_rel(&self) -> Option<String> {
        self.crate_path.clone().or_else(|| {
            self.board_crate
                .as_ref()
                .map(|c| format!("packages/boards/{c}"))
        })
    }

    /// issue 0606 — the descriptor's DIRECTORY as an alias:
    /// `packages/boards/nros-board-<x>/nros-board.toml` → `<x>`.
    ///
    /// `None` for an in-memory descriptor (no `source`). Not injective: one
    /// directory can hold several witnesses (the two NuttX boards), which is
    /// why the caller treats several matches as an ambiguity rather than
    /// picking one.
    pub fn directory_alias(&self) -> Option<String> {
        let src = self.source.as_deref()?;
        let dir = std::path::Path::new(src).parent()?.file_name()?.to_str()?;
        Some(dir.strip_prefix("nros-board-").unwrap_or(dir).to_string())
    }

    /// Resolved board capabilities — the declared `[board.capabilities]` block,
    /// or platform-inferred conservative defaults when omitted (241.C migration).
    pub fn capabilities(&self) -> BoardCapabilities {
        self.capabilities
            .unwrap_or_else(|| BoardCapabilities::inferred(self.platform))
    }

    /// RFC-0140 D10 (phase-581 W15) — whether an image of this board runs as a
    /// process with an environment: `[board.capabilities] process_env` where
    /// the board states it, else its platform's answer (Decisions 8, 9): a
    /// POSIX host process, a threadx-linux one and a NuttX one have an
    /// environment; FreeRTOS, ThreadX on a target, Zephyr (`native_sim`
    /// included: its picolibc `getenv` sees no host variable) and bare metal
    /// do not. A FreeRTOS board that runs as a host process (freertos-posix)
    /// states `true`.
    #[must_use]
    pub fn has_process_env(&self) -> bool {
        use PlatformKind::*;
        self.capabilities
            .and_then(|c| c.process_env)
            .unwrap_or(matches!(self.platform, Posix | ThreadxLinux | Nuttx))
    }

    /// Whether the board declared its capabilities explicitly (vs relying on the
    /// platform-inferred defaults). Used by the migration lint.
    pub fn has_declared_capabilities(&self) -> bool {
        self.capabilities.is_some()
    }

    /// phase-351 W4 — the netstack this deploy will build with, or an error
    /// naming what the board actually supports.
    ///
    /// `requested` is `[board_config.<board>].netstack`. `None` takes the board's
    /// first declared stack, which is why the list is ordered. A board that
    /// declares NO stacks makes no choice: naming one there is an error too,
    /// because silently ignoring it is how a deploy ends up believing it
    /// selected something.
    pub fn resolve_netstack<'a>(
        &'a self,
        requested: Option<&'a str>,
    ) -> Result<Option<&'a str>, NetstackError> {
        match (requested, self.supported_netstacks.first()) {
            (None, default) => Ok(default.map(String::as_str)),
            (Some(want), None) => Err(NetstackError::BoardSelectsNone {
                board: self.names.first().cloned().unwrap_or_default(),
                requested: want.to_string(),
            }),
            (Some(want), Some(_)) => {
                if self.supported_netstacks.iter().any(|s| s == want) {
                    Ok(Some(want))
                } else {
                    Err(NetstackError::Unsupported {
                        board: self.names.first().cloned().unwrap_or_default(),
                        requested: want.to_string(),
                        supported: self.supported_netstacks.clone(),
                    })
                }
            }
        }
    }

    /// The `cargo_config` template an image linked `link` builds with
    /// (RFC-0144 D2): the board's own for a static image; for a dynamic one,
    /// the same text with each `[target.<triple>]` table replaced by
    /// `[board.linux] dynamic_cargo_config`'s and the board's loader added to
    /// its `rustflags`. `link` is the image's statement, `None` when it
    /// states none.
    ///
    /// `sysroot` is the located [`BoardLinux::sysroot`], which a dynamic
    /// image cannot build without; the caller locates it
    /// (`link_check::dynamic_sysroot`).
    pub fn cargo_config_for(
        &self,
        link: Option<nros_orchestration_ir::link_mode::LinkMode>,
        sysroot: Option<&Path>,
    ) -> Result<Option<String>, String> {
        let names = self.names.join(", ");
        let (Some(linux), Some(_)) = (&self.linux, self.dynamic_loader_for(link)?) else {
            return Ok(self.cargo_config.clone());
        };
        let Some(sysroot) = sysroot else {
            return Err(format!(
                "board `{names}`: a dynamic image needs `{}` located, and none was given",
                linux.sysroot
            ));
        };
        let mut doc: toml_edit::DocumentMut = self
            .cargo_config
            .as_deref()
            .unwrap_or_default()
            .parse()
            .map_err(|e| format!("board `{names}`: its `cargo_config` does not parse: {e}"))?;
        let dynamic: toml_edit::DocumentMut = linux
            .dynamic_cargo_config
            .replace("${sysroot}", &path_for_template(sysroot))
            .parse()
            .map_err(|e| {
                format!("board `{names}`: `[board.linux] dynamic_cargo_config` does not parse: {e}")
            })?;
        let Some(targets) = dynamic.get("target").and_then(toml_edit::Item::as_table) else {
            return Err(format!(
                "board `{names}`: `[board.linux] dynamic_cargo_config` states no \
                 `[target.<triple>]` table"
            ));
        };
        let loader = format!("link-arg=-Wl,--dynamic-linker={}", linux.dynamic_loader);
        for (triple, table) in targets.iter() {
            let mut table = table.clone();
            if let Some(t) = table.as_table_mut() {
                let flags = t
                    .entry("rustflags")
                    .or_insert(toml_edit::value(toml_edit::Array::new()));
                let Some(arr) = flags.as_array_mut() else {
                    return Err(format!(
                        "board `{names}`: `[board.linux] dynamic_cargo_config` \
                         `[target.{triple}] rustflags` is not a list"
                    ));
                };
                arr.push("-C");
                arr.push(loader.as_str());
            }
            let root = doc.as_table_mut();
            if !root.contains_key("target") {
                let mut implicit = toml_edit::Table::new();
                implicit.set_implicit(true);
                root.insert("target", toml_edit::Item::Table(implicit));
            }
            root["target"][triple] = table;
        }
        Ok(Some(doc.to_string()))
    }

    /// The device loader a DYNAMIC image names as its interpreter
    /// (RFC-0144 D2): `Some` for an image stating `link = "dynamic"` on a board
    /// with `[board.linux]`, `None` for a static one. An image stating `link`
    /// on a board without that table is refused, since nothing there links
    /// either way.
    pub fn dynamic_loader_for(
        &self,
        link: Option<nros_orchestration_ir::link_mode::LinkMode>,
    ) -> Result<Option<&str>, String> {
        use nros_orchestration_ir::link_mode::LinkMode;
        match (&self.linux, link) {
            (None, None) => Ok(None),
            (None, Some(m)) => Err(format!(
                "the image states `link = \"{}\"`, and board `{}` takes no link mode: only \
                 a cross Linux board with a `[board.linux]` table links its images either \
                 way. Remove `link` from the image.",
                m.as_str(),
                self.names.join(", ")
            )),
            (Some(l), Some(LinkMode::Dynamic)) => Ok(Some(l.dynamic_loader.as_str())),
            (Some(_), _) => Ok(None),
        }
    }

    /// Render `cargo_config` with `${workspace}` resolved to `workspace`.
    pub fn cargo_config_rendered(&self, workspace: &Path) -> Option<String> {
        let ws = path_for_template(workspace);
        self.cargo_config
            .as_ref()
            .map(|body| body.replace("${workspace}", &ws))
    }

    /// The QEMU line up to `-kernel`, from `[board.run.qemu]` (phase-528 W2),
    /// with the NIC model on QEMU's user network: the board's plan args
    /// ([`BoardRun::qemu_plan_args`]) rendered by `nros_qemu_ladder::plan_line`,
    /// the renderer `nros run`'s `qemu` runner and the test harness use too
    /// (phase-544 W1).
    #[must_use]
    pub fn qemu_argv(&self) -> Option<Vec<String>> {
        let run = self.run.as_ref()?;
        let mut args = run.qemu_plan_args()?;
        if let Some(model) = run.qemu.as_ref().and_then(|q| q.nic_model.as_ref()) {
            args.insert("nic".into(), format!("user,model={model}"));
        }
        let line = nros_qemu_ladder::plan_line(&args).ok()?;
        let mut v = vec![line.exe];
        v.extend(line.before_kernel);
        Some(v)
    }

    /// The cargo `runner` the generated settings carry for this board: the
    /// QEMU line with a bare `qemu-system-*`, which cargo runs from `PATH`
    /// with the image appended. `nros build`'s printed step resolves the
    /// program through the QEMU ladder instead.
    #[must_use]
    pub fn cargo_runner(&self) -> Option<String> {
        self.qemu_argv().map(|v| v.join(" "))
    }
}

/// Escape a path for embedding inside a double-quoted TOML string.
/// Resolve the paths a definition states relative to its own directory
/// (RFC-0135 D2): `${board_dir}` in `cargo_config`, and `crate_path`.
/// `rel_base` is the nano-ros root for an in-tree definition (its crate path
/// stays root-relative, as committed artifacts need), `None` for one found
/// through another root (absolute).
fn resolve_board_dir(
    mut b: BoardDescriptor,
    dir: &Path,
    rel_base: Option<&Path>,
) -> BoardDescriptor {
    if let Some(text) = b.cargo_config.as_mut()
        && text.contains("${board_dir}")
    {
        let abs = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        *text = text.replace("${board_dir}", &path_for_template(&abs));
    }
    // #6046 -- `[board.c] include_dirs` may name the board's own directory.
    if let Some(c) = b.c.as_mut() {
        let abs = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
        for d in &mut c.include_dirs {
            *d = d.replace("${board_dir}", &abs.display().to_string());
        }
    }
    // A `{ path }` module is the descriptor's own: anchor it to the
    // descriptor's directory now, so no later step resolves it against a cwd.
    if let Some(z) = b.zephyr.as_mut() {
        for m in &mut z.modules {
            if let BoardZephyrModule::Path(p) = m {
                p.path = normalize_lexically(&dir.join(&p.path))
                    .display()
                    .to_string();
            }
        }
    }
    if b.board_crate.is_some() {
        let joined = normalize_lexically(&dir.join(b.crate_path.as_deref().unwrap_or(".")));
        let shown = match rel_base {
            Some(ws) => match joined.strip_prefix(normalize_lexically(ws)) {
                Ok(rel) => rel
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/"),
                Err(_) => joined.display().to_string(),
            },
            None => joined.display().to_string(),
        };
        b.crate_path = Some(shown);
    }
    b
}

/// `a/./b/../c` -> `a/c`, without touching the filesystem.
fn normalize_lexically(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

fn path_for_template(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
}

/// One descriptor parsed from `nros-board.toml` text, for tests in other
/// modules (the file type is private to this one).
#[cfg(test)]
pub(crate) fn parse_one_for_test(text: &str) -> BoardDescriptor {
    BoardFile::parse(text)
        .expect("a test descriptor parses")
        .boards
        .into_iter()
        .next()
        .expect("one [[board]]")
}

/// `deny_unknown_fields` here too: the file level is where a whole MISPLACED
/// table lands (a `[bard]` typo, say). Without it the file parses and the
/// table vanishes.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct BoardFile {
    #[serde(default, rename = "board")]
    boards: Vec<BoardDescriptor>,
    /// RFC-0103 D6 — `[knobs]`, the board rung of the RFC-0049 ladder, at the
    /// top level because the file kind already says who owns it; it applies to
    /// every `[[board]]` here. Its reader is `nros-platform-config`'s
    /// `BoardKnobsFile`, which a build script reaches through
    /// `NROS_BOARD_TOML`. This reader does not USE knobs; it TYPES them with
    /// the ladder's own schema (every tenant denies unknown keys) so a knob
    /// typo fails at catalog load naming the key and the descriptor, not in
    /// some build script three frames later. Issue 2194 — it takes every
    /// registry knob (`Knobs::deserialize_board`), and the ones no typed
    /// tenant holds are carried by `cmd::leaf_settings::board_rung`.
    #[serde(
        default,
        deserialize_with = "nros_board_build::platform_config::Knobs::deserialize_board_opt"
    )]
    #[allow(dead_code)] // validated by parsing; read by `BoardKnobsFile`
    knobs: Option<nros_board_build::platform_config::Knobs>,
}

impl BoardFile {
    /// Parse one `nros-board.toml`.
    ///
    /// The knob section is the top-level `[knobs]` (RFC-0103 D6), typed
    /// directly by the struct. One per-entry table is acknowledged here rather
    /// than modelled as a `BoardDescriptor` field — that struct is built
    /// literally in several places, and it is another reader's schema (the
    /// `priority_plan` rule — acknowledged here, interpreted elsewhere):
    /// `[board.net]` (phase-484 W4b) is VALIDATED against `BoardNet`, then
    /// removed before the typed parse.
    ///
    /// `[board.knobs]`, the retired per-entry spelling of `[knobs]`
    /// (phase-445 W2; deprecated in release 0.5.0-nros2), is REFUSED naming
    /// `[knobs]` (phase-484 W8) — in the words `nros-platform-config`'s build
    /// script reader refuses it with.
    ///
    /// A file with neither takes the direct typed parse, so its errors keep
    /// their line/column spans.
    ///
    /// phase-528 W2 — a launch string in either retired place (a
    /// `cargo_config` `[target.<triple>] runner`, `[board.zephyr] runner`) is
    /// refused naming `[board.run]`, and `[board.run]` / `[board.console]` are
    /// checked for the shapes serde cannot express.
    fn parse(text: &str) -> Result<Self, toml::de::Error> {
        let custom = <toml::de::Error as serde::de::Error>::custom;
        if let Ok(table) = text.parse::<toml::Table>()
            && let Some(msg) = retired_runner(&table)
        {
            return Err(custom(msg));
        }
        let file = Self::parse_typed(text)?;
        for b in &file.boards {
            let err = b
                .run
                .as_ref()
                .and_then(BoardRun::shape_error)
                .or_else(|| {
                    b.console
                        .as_ref()
                        .and_then(|c| c.validate("`[board.console]`", true).err())
                })
                .or_else(|| {
                    b.flash
                        .as_ref()
                        .and_then(|f| f.validate("`[board.flash]`", true).err())
                });
            if let Some(e) = err {
                return Err(custom(format!("board {}: {e}", b.names.join("/"))));
            }
        }
        Ok(file)
    }

    /// [`Self::parse`], with every `[[board]]` whose `platform` is not a
    /// built-in kind resolved to its family through `families` (issue 2310).
    ///
    /// The resolved family replaces `platform` and the authored name moves to
    /// `platform_name`, so everything downstream reads a closed `PlatformKind`
    /// exactly as it does for an in-tree board. A file naming only built-in
    /// platforms takes [`Self::parse`] untouched, so its errors keep their
    /// spans.
    fn parse_resolving(text: &str, families: &PlatformFamilies) -> Result<Self, toml::de::Error> {
        let custom = <toml::de::Error as serde::de::Error>::custom;
        let Ok(mut table) = text.parse::<toml::Table>() else {
            return Self::parse(text);
        };
        let mut rewrote = false;
        if let Some(toml::Value::Array(boards)) = table.get_mut("board") {
            for entry in boards.iter_mut() {
                let toml::Value::Table(t) = entry else {
                    continue;
                };
                let names = t
                    .get("names")
                    .and_then(|n| n.as_array())
                    .map(|n| {
                        n.iter()
                            .filter_map(|v| v.as_str())
                            .collect::<Vec<_>>()
                            .join("/")
                    })
                    .unwrap_or_default();
                if t.contains_key("platform_name") {
                    return Err(custom(format!(
                        "board {names}: `platform_name` is derived from `platform` and \
                         cannot be stated; name the platform in `platform`"
                    )));
                }
                let Some(authored) = t.get("platform").and_then(|p| p.as_str()) else {
                    continue;
                };
                // orin-spe keeps its own refusal (`parse_typed`).
                if PlatformKind::from_kebab(authored).is_some() || authored == "orin-spe" {
                    continue;
                }
                let authored = authored.to_string();
                let kind = families.resolve(&authored).map_err(|e| {
                    custom(crate::diag::prefix_detail(&format!("board {names}: "), &e))
                })?;
                if let Some(stated) = t.get("platform_feature").and_then(|f| f.as_str())
                    && stated != kind.platform_feature()
                {
                    return Err(custom(format!(
                        "board {names}: `platform_feature = \"{stated}\"` disagrees with \
                         platform `{authored}`'s family `{}`, which selects `{}`; drop the \
                         line, it is derived",
                        kind.kebab(),
                        kind.platform_feature()
                    )));
                }
                t.insert("platform".into(), toml::Value::String(kind.kebab().into()));
                t.insert("platform_name".into(), toml::Value::String(authored));
                rewrote = true;
            }
        }
        if !rewrote {
            return Self::parse(text);
        }
        let text = toml::to_string(&table).map_err(|e| custom(e.to_string()))?;
        Self::parse(&text)
    }

    fn parse_typed(text: &str) -> Result<Self, toml::de::Error> {
        let direct = toml::from_str::<BoardFile>(text);
        let Err(first) = direct else {
            return direct;
        };
        let Ok(mut table) = text.parse::<toml::Table>() else {
            return Err(first);
        };
        let mut stripped = false;
        if let Some(toml::Value::Array(boards)) = table.get_mut("board") {
            for entry in boards.iter_mut() {
                if let toml::Value::Table(t) = entry
                    && t.get("platform").and_then(|p| p.as_str()) == Some("orin-spe")
                {
                    return Err(<toml::de::Error as serde::de::Error>::custom(
                        RETIRED_ORIN_SPE_PLATFORM,
                    ));
                }
                if let toml::Value::Table(t) = entry
                    && t.contains_key("knobs")
                {
                    let names = t
                        .get("names")
                        .and_then(|n| n.as_array())
                        .map(|n| {
                            n.iter()
                                .filter_map(|v| v.as_str())
                                .collect::<Vec<_>>()
                                .join("/")
                        })
                        .unwrap_or_default();
                    return Err(<toml::de::Error as serde::de::Error>::custom(format!(
                        "board {names}: {}",
                        nros_board_build::platform_config::retired_board_knobs_refusal()
                    )));
                }
                if let toml::Value::Table(t) = entry
                    && let Some(net) = t.remove("net")
                {
                    net.try_into::<nros_board_build::platform_config::BoardNet>()?;
                    stripped = true;
                }
            }
        }
        if !stripped {
            return Err(first);
        }
        toml::Value::Table(table).try_into()
    }
}

/// The refusal for a launch string left in a retired place, if any entry of
/// the raw `[[board]]` array carries one.
fn retired_runner(table: &toml::Table) -> Option<String> {
    let boards = table.get("board")?.as_array()?;
    for entry in boards {
        let Some(t) = entry.as_table() else { continue };
        let names = t
            .get("names")
            .and_then(|n| n.as_array())
            .map(|n| {
                n.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join("/")
            })
            .unwrap_or_default();
        if t.get("zephyr")
            .and_then(|z| z.as_table())
            .is_some_and(|z| z.contains_key("runner"))
        {
            return Some(format!(
                "board {names}: `[board.zephyr] runner` is retired — {RETIRED_RUNNER}"
            ));
        }
        let Some(cfg) = t.get("cargo_config").and_then(|c| c.as_str()) else {
            continue;
        };
        let Ok(doc) = cfg.parse::<toml::Table>() else {
            continue;
        };
        let Some(targets) = doc.get("target").and_then(|t| t.as_table()) else {
            continue;
        };
        for (triple, body) in targets {
            if body.as_table().is_some_and(|b| b.contains_key("runner")) {
                return Some(format!(
                    "board {names}: `cargo_config` `[target.{triple}] runner` is retired — \
                     {RETIRED_RUNNER}"
                ));
            }
        }
    }
    None
}

/// `platform = "orin-spe"` is refused by name rather than left to serde's
/// "unknown variant" list. The Orin SPE is a BOARD over FreeRTOS (NVIDIA's
/// FSP kernel), never a platform of its own (RFC-0064): the ~~`OrinSpe`~~ kind it
/// replaced built such a descriptor as bare-metal. Orin SPE is not supported (phase-418, closed).
// Why: docs/roadmap/archived/phase-418-orin-safety-island-and-spe.md.
const RETIRED_ORIN_SPE_PLATFORM: &str = "`platform = \"orin-spe\"` is not a platform: the Orin SPE \
     runs FreeRTOS (NVIDIA's FSP), so its descriptor states `platform = \"freertos\"`. \
     nano-ros does not support the Orin SPE: no board package for it exists, \
     so there is no board to build for";

/// The `[build]` / `[target.<triple>]` shape of a `cargo_config` template.
#[derive(Debug, Default, Deserialize)]
struct CargoConfigTemplate {
    #[serde(default)]
    build: Option<CargoConfigBuild>,
    #[serde(default)]
    target: std::collections::BTreeMap<String, toml::Value>,
}

#[derive(Debug, Default, Deserialize)]
struct CargoConfigBuild {
    #[serde(default)]
    target: Option<String>,
}

/// The rustc triple a board's `cargo_config` template states.
///
/// Issue 0951 — a board descriptor does not record its triple as DATA. It
/// records a `.cargo/config.toml` template, and the triple is in there: as
/// `[build] target = "..."`, or as the sole `[target.<triple>]` header. Every
/// shipped descriptor uses one of those two and NONE sets the `target` field
/// on `[[board]]` that `BoardDescriptor::target` expects — so that field has
/// been `None` for every board, and `nros build` has been copying the `None`
/// into `ImagePlan.target` (build.rs) without anyone noticing.
///
/// Parsed as TOML rather than matched with a regex: it IS a TOML document, and
/// a regex over it would also match a triple mentioned inside a rustflag.
///
/// Inferred only when UNAMBIGUOUS — `[build].target` wins; otherwise exactly
/// one `[target.*]` key. A template with several is genuinely multi-triple and
/// must not be collapsed to whichever came first.
fn target_from_cargo_config(cargo_config: &str) -> Option<String> {
    let parsed: CargoConfigTemplate = toml::from_str(cargo_config).ok()?;
    if let Some(t) = parsed.build.and_then(|b| b.target) {
        return Some(triple_of_build_target(&t).to_string());
    }
    let mut keys = parsed.target.into_keys();
    match (keys.next(), keys.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

/// The triple a `[build] target` value names.
///
/// A bare triple names itself. A path to a custom target spec
/// (`…/riscv32imac-unknown-nuttx-elf.json`) names its FILE STEM — which is how
/// cargo itself names that target: the `[target.<triple>]` table it reads, the
/// `<target-dir>/<triple>/` component it writes. The nuttx-riscv board states
/// its triple this way (phase-445), because only its own spec turns off the
/// `--eh-frame-hdr` the riscv-none-elf ld rejects; everything downstream
/// (preflight's `config/rust-targets.txt` lookup, artifact locators) wants the
/// triple, never the path.
#[must_use]
pub fn triple_of_build_target(value: &str) -> &str {
    match value.strip_suffix(".json") {
        Some(path) => path.rsplit(['/', '\\']).next().unwrap_or(path),
        None => value,
    }
}

impl BoardFile {
    /// Fill each board's `target` from its `cargo_config` template when the
    /// board did not state one. An authored `target` always wins.
    fn with_inferred_targets(mut self) -> Vec<BoardDescriptor> {
        for b in &mut self.boards {
            if b.target.is_none()
                && let Some(cfg) = b.cargo_config.as_deref()
                && let Some(t) = target_from_cargo_config(cfg)
            {
                b.target = Some(t);
            }
            b.apply_conventions();
        }
        self.boards
    }
}

/// Every board descriptor discovered under `<workspace>/packages/boards`.
#[derive(Debug, Default)]
pub struct BoardCatalog {
    descriptors: Vec<BoardDescriptor>,
    /// Where the descriptors were looked for, in search order, as a reader
    /// would name each place: a key found in none of them is refused naming
    /// these (RFC-0135 D8), so a user can see where a board was not found.
    roots: Vec<String>,
}

/// Where a board's out-of-tree platform is looked up, and the lookup
/// (issue 2310).
///
/// The platform search path, earliest root winning, as
/// `PlatformsTree::load_search_path` merges it: `$NROS_PLATFORMS_DIR`, the
/// catalog's extra board roots (a porter's `nros new platform` and `nros new
/// board` write side by side), the parents of package dirs that ARE platform
/// packages, then the checkout's `packages/platform` and `config`. The tree is
/// loaded on the first non-built-in name, so a catalog of built-in boards
/// never reads a platform descriptor.
#[derive(Debug, Default)]
pub struct PlatformFamilies {
    roots: Vec<PathBuf>,
    tree: std::cell::OnceCell<Result<nros_board_build::platform_config::PlatformsTree, String>>,
}

impl PlatformFamilies {
    /// Over an explicit search path (tests).
    pub fn new(roots: Vec<PathBuf>) -> Self {
        Self {
            roots,
            tree: std::cell::OnceCell::new(),
        }
    }

    fn for_catalog(workspace: &Path, extra_roots: &[PathBuf], pkg_dirs: &[PathBuf]) -> Self {
        let mut roots: Vec<PathBuf> = std::env::var("NROS_PLATFORMS_DIR")
            .ok()
            .map(|v| {
                v.split(':')
                    .filter(|s| !s.is_empty())
                    .map(PathBuf::from)
                    .collect()
            })
            .unwrap_or_default();
        roots.extend(extra_roots.iter().cloned());
        for dir in pkg_dirs {
            if dir
                .join(nros_board_build::platform_config::PLATFORM_CONFIG_FILENAME)
                .is_file()
                && let Some(parent) = dir.parent()
            {
                roots.push(parent.to_path_buf());
            }
        }
        roots.push(workspace.join("packages/platform"));
        roots.push(workspace.join("config"));
        let mut seen = Vec::new();
        roots.retain(|r| {
            let keep = !seen.contains(r);
            seen.push(r.clone());
            keep
        });
        Self::new(roots)
    }

    /// The built-in family `name` builds as ([`PlatformKind::resolve_family`]).
    pub fn resolve(&self, name: &str) -> Result<PlatformKind, String> {
        let tree = self.tree.get_or_init(|| {
            crate::configure_stamp::load_platforms_tree(&self.roots).map_err(|e| e.to_string())
        });
        let tree = tree
            .as_ref()
            .map_err(|e| format!("platform `{name}`: loading platform descriptors: {e}"))?;
        PlatformKind::resolve_family(name, &|n| {
            tree.inherits_of(n).map(|i| i.map(str::to_string))
        })
    }
}

/// Extra board-search roots from `$NROS_EXTRA_BOARD_PATH` (PATH-style
/// separator). Each entry is a directory shaped like `packages/boards/` —
/// immediate subdirectories carrying `nros-board.toml` (or a
/// `boards/<name>/board.cmake` bundle). This is the out-of-tree escape
/// hatch the vendored-tree workflow needs: without it, a consumer board
/// had to be copied INTO the checkout for the catalog to see it.
///
/// Missing entries are skipped silently — the variable rides shell
/// profiles, and a path that only exists on the CI host must not break a
/// laptop run.
pub fn extra_board_roots() -> Vec<PathBuf> {
    match std::env::var_os("NROS_EXTRA_BOARD_PATH") {
        Some(v) => std::env::split_paths(&v)
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
            .collect(),
        None => Vec::new(),
    }
}

impl BoardDescriptor {
    /// The board definition this descriptor was read from, as a path a
    /// refusal can open: [`Self::source`] is relative to the nano-ros root
    /// for an in-tree board and absolute otherwise. `None` when the
    /// descriptor came from no file, or an in-tree one with no root to
    /// resolve it against.
    #[must_use]
    pub fn source_file(&self, nano_ros_root: Option<&Path>) -> Option<PathBuf> {
        let src = Path::new(self.source.as_deref()?);
        if src.is_absolute() {
            return Some(src.to_path_buf());
        }
        nano_ros_root.map(|r| r.join(src))
    }
}

impl BoardCatalog {
    /// Load every `packages/boards/*/nros-board.toml` under `workspace`,
    /// plus every root named by `$NROS_EXTRA_BOARD_PATH`.
    pub fn load(workspace: &Path) -> Result<Self, BoardLoadError> {
        Self::load_with_extra(workspace, &extra_board_roots())
    }

    /// [`Self::load`] with the extra roots passed explicitly (tests; env
    /// mutation is process-global and racy under a parallel test runner).
    pub fn load_with_extra(
        workspace: &Path,
        extra_roots: &[PathBuf],
    ) -> Result<Self, BoardLoadError> {
        let families = PlatformFamilies::for_catalog(workspace, extra_roots, &[]);
        Self::load_with_families(workspace, extra_roots, &families)
    }

    fn load_with_families(
        workspace: &Path,
        extra_roots: &[PathBuf],
        families: &PlatformFamilies,
    ) -> Result<Self, BoardLoadError> {
        let boards_dir = workspace.join("packages/boards");
        let mut descriptors = Vec::new();
        Self::load_root(&boards_dir, Some(workspace), families, &mut descriptors)?;
        for root in extra_roots {
            // Extra-root descriptors keep an ABSOLUTE `source`: the
            // workspace-relative invariant exists so IN-TREE paths in
            // committed artifacts don't drift per host, and an out-of-tree
            // board is by definition not in a committed nano-ros artifact.
            // `nano_ros_root.join(abs)` resolves to the absolute path, so
            // `NROS_BOARD_TOML` consumers keep working unchanged.
            Self::load_root(root, None, families, &mut descriptors)?;
        }
        let mut roots = vec![boards_dir.display().to_string()];
        roots.extend(
            extra_roots
                .iter()
                .map(|r| format!("{} (from $NROS_EXTRA_BOARD_PATH)", r.display())),
        );
        Ok(Self { descriptors, roots })
    }

    /// [`Self::load`] plus board descriptors carried by the USER's own
    /// workspace packages.
    ///
    /// A board is a package. `src/my_board/nros-board.toml` is discovered the
    /// same way `src/talker_pkg` is, so declaring a board for a workspace
    /// needs no environment variable, no path outside the tree, and nothing
    /// copied into the nano-ros checkout — the colcon property that everything
    /// a workspace needs lives in the workspace.
    ///
    /// `$NROS_EXTRA_BOARD_PATH` stays, and stays useful: a board shared by
    /// SEVERAL workspaces has no single workspace to live in. What changes is
    /// which one is the default answer.
    pub fn load_with_packages(
        workspace: &Path,
        pkg_dirs: &[PathBuf],
    ) -> Result<Self, BoardLoadError> {
        Self::load_with_packages_and_extra(workspace, &extra_board_roots(), pkg_dirs)
    }

    /// [`Self::load_with_packages`] with the extra roots stated rather than read
    /// from the environment.
    pub(crate) fn load_with_packages_and_extra(
        workspace: &Path,
        extra: &[PathBuf],
        pkg_dirs: &[PathBuf],
    ) -> Result<Self, BoardLoadError> {
        let families = PlatformFamilies::for_catalog(workspace, extra, pkg_dirs);
        let mut catalog = Self::load_with_families(workspace, extra, &families)?;
        catalog.absorb_packages(pkg_dirs, &families)?;
        if !pkg_dirs.is_empty() {
            catalog.roots.push(format!(
                "the workspace's {} package(s), each one's nros-board.toml",
                pkg_dirs.len()
            ));
        }
        Ok(catalog)
    }

    /// Load `<pkg>/nros-board.toml` for each package that carries one.
    ///
    /// Package dirs are named INDIVIDUALLY rather than scanning their parent:
    /// a workspace's layout is whatever its packages say it is, and a parent
    /// scan would also read directories that discovery deliberately excluded.
    fn absorb_packages(
        &mut self,
        pkg_dirs: &[PathBuf],
        families: &PlatformFamilies,
    ) -> Result<(), BoardLoadError> {
        // A package that is ALSO on `$NROS_EXTRA_BOARD_PATH` was loaded from
        // there already. It is one board reached by two roads, not two boards:
        // absorbing it again made every image naming it "ambiguous -- 2
        // descriptors claim it", both rows citing the same file.
        let loaded: std::collections::HashSet<PathBuf> = self
            .descriptors
            .iter()
            .filter_map(|d| d.source.as_deref())
            .filter_map(|s| std::fs::canonicalize(s).ok())
            .collect();
        for dir in pkg_dirs {
            let descriptor_path = dir.join("nros-board.toml");
            if !descriptor_path.is_file() {
                continue;
            }
            if std::fs::canonicalize(&descriptor_path).is_ok_and(|p| loaded.contains(&p)) {
                continue;
            }
            // Issue 2478 — a descriptor is a configure input outside the
            // project, so the read is recorded for the configure stamp; issue
            // 2957 — as SCANNED, since the catalog reads every descriptor it
            // finds: the one a board key resolves to is promoted by
            // `resolve_deploy`.
            let text = crate::configure_stamp::read_scanned(&descriptor_path)
                .map_err(|e| BoardLoadError::Io(descriptor_path.clone(), e))?;
            let file = BoardFile::parse_resolving(&text, families)
                .map_err(|e| BoardLoadError::Parse(descriptor_path.clone(), e))?;
            // Absolute, like an extra root and for the same reason: the
            // workspace-relative form exists so IN-TREE paths in committed
            // nano-ros artifacts do not drift per host, and a user's board is
            // not in one.
            let abs = descriptor_path.display().to_string();
            for mut b in file.with_inferred_targets() {
                check_host_cores(&b, &descriptor_path)?;
                b.source = Some(abs.clone());
                b.root = Some("workspace".to_string());
                self.descriptors.push(resolve_board_dir(b, dir, None));
            }
        }
        Ok(())
    }

    /// Append every `<root>/*/nros-board.toml` to `descriptors`.
    /// `rel_base = Some(ws)` records workspace-relative sources (in-tree);
    /// `None` records absolute ones (extra roots).
    /// Directories under `root` holding an `nros-board.toml`.
    ///
    /// RFC-0064 R5 D2. This used to be a single `read_dir` one level below the
    /// root, which had two consequences worth stating because both were load
    /// bearing:
    ///
    /// * A BUNDLE board could not own a descriptor. `fvp-aemv8r-smp` lives at
    ///   `nros-board-zephyr/boards/fvp-aemv8r-smp/`, one level too deep, and
    ///   resolved only because ~~`attach_bundle_aliases`~~ read its `board.cmake`
    ///   and pushed the bundle name onto the `zephyr` descriptor as an ALIAS.
    ///   The FVP board therefore had no descriptor at all — it borrowed one.
    ///   RFC-0064 R5 D4 deletes `board.cmake`, so the depth is a prerequisite.
    /// * A board could exist without ever announcing itself, because this walk
    ///   found descriptors and `provider_scan` found announcements, and nothing
    ///   compared them. See [`Self::require_announcement`].
    ///
    /// The prune and ignore rules are `cargo_nano_ros::provider_scan`'s, reached
    /// by `pub` rather than copied: a second list is how the two walks diverged
    /// in the first place (issue 0809 is the same defect one lane over).
    ///
    /// The recursion does NOT descend into a directory that already holds a
    /// descriptor. A board is a package, and a package does not contain another
    /// package — colcon's rule, and it keeps a board crate's own `target/`
    /// escapees from reading as nested boards even if a prune rule ever misses.
    /// A descriptor must sit beside a `package.xml` that announces a board.
    ///
    /// RFC-0064 R5 D5. A provider says what it IS in `package.xml` and what it
    /// LOWERS TO in the descriptor; with only the second half it resolves here
    /// and is invisible to `provider_scan` and to every consumer that reaches
    /// providers through it. That asymmetry is not hypothetical — phase-385
    /// landed `nros-board-mps3-an536-freertos` with a descriptor and no
    /// announcement and no gate said so, because the in-tree gate skipped any
    /// descriptor whose `package.xml` was absent (a migration ratchet that
    /// outlived its migration).
    ///
    /// Checked HERE and not only in the gate, because the gate sees the
    /// nano-ros tree and this sees a consumer's own boards and
    /// `$NROS_EXTRA_BOARD_PATH` too — the case the gate structurally cannot
    /// reach.
    ///
    /// Deliberately shallow: it requires the FILE and the `kind="board"` tag,
    /// not that the names match. Name equality is
    /// `check-provider-announcements`'s job and it needs a TOML parse this
    /// walk has not done yet.
    fn require_announcement(dir: &Path, descriptor_path: &Path) -> Result<(), BoardLoadError> {
        let pkg_xml = dir.join("package.xml");
        let announced = std::fs::read_to_string(&pkg_xml)
            .ok()
            .is_some_and(|body| Self::announces_a_board(&body));
        if announced {
            return Ok(());
        }
        Err(BoardLoadError::Unannounced {
            descriptor: descriptor_path.to_path_buf(),
            package_xml: pkg_xml,
        })
    }

    /// Does this `package.xml` body carry a `kind="board"` provision?
    ///
    /// Comments are stripped first, for issue 0516's reason: a provider's
    /// `package.xml` documents the tag in a comment, and a scan that cannot
    /// tell a comment from a declaration counts the documentation as the
    /// announcement. Every board `package.xml` in this tree has such a comment,
    /// so without the strip this check passes on a file that announces nothing.
    fn announces_a_board(body: &str) -> bool {
        let mut stripped = String::with_capacity(body.len());
        let mut rest = body;
        while let Some(start) = rest.find("<!--") {
            stripped.push_str(&rest[..start]);
            match rest[start..].find("-->") {
                Some(end) => rest = &rest[start + end + 3..],
                None => return stripped.contains("<nano_ros_provides") && false,
            }
        }
        stripped.push_str(rest);
        stripped.split("<nano_ros_provides").skip(1).any(|tag| {
            let tag = tag.split('>').next().unwrap_or("");
            tag.contains(r#"kind="board""#) || tag.contains("kind='board'")
        })
    }

    pub(crate) fn collect_board_dirs(
        dir: &Path,
        depth: usize,
        out: &mut Vec<PathBuf>,
    ) -> Result<(), BoardLoadError> {
        // A root the caller named is a root the caller meant, so a marker only
        // opts out BELOW it — provider_scan's `depth > 0` rule, same reasoning.
        if depth > 0 && cargo_nano_ros::provider_scan::is_ignored_dir(dir) {
            return Ok(());
        }
        if dir.join("nros-board.toml").is_file() {
            out.push(dir.to_path_buf());
            return Ok(());
        }
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if depth > 0 => {
                // Unreadable subdirectory: skip it. Only the ROOT being
                // unreadable is an error the caller must hear about.
                let _ = e;
                return Ok(());
            }
            Err(e) => return Err(BoardLoadError::Io(dir.to_path_buf(), e)),
        };
        for entry in entries {
            let entry = entry.map_err(|e| BoardLoadError::Io(dir.to_path_buf(), e))?;
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') || cargo_nano_ros::provider_scan::is_pruned_dir(name) {
                continue;
            }
            Self::collect_board_dirs(&path, depth + 1, out)?;
        }
        out.sort();
        Ok(())
    }

    fn load_root(
        root: &Path,
        rel_base: Option<&Path>,
        families: &PlatformFamilies,
        descriptors: &mut Vec<BoardDescriptor>,
    ) -> Result<(), BoardLoadError> {
        let mut dirs = Vec::new();
        // Issue 2498 — what this search finds is a configure input: a
        // descriptor added here later can claim a board an image uses.
        crate::configure_stamp::record_search(root, crate::configure_stamp::Search::Boards);
        // The in-tree dir must exist; an extra root was existence-checked by
        // `extra_board_roots`, so a race here is still an error.
        Self::collect_board_dirs(root, 0, &mut dirs)?;
        for dir in dirs {
            let descriptor_path = dir.join("nros-board.toml");
            Self::require_announcement(&dir, &descriptor_path)?;
            // Issue 2478 — a descriptor is a configure input outside the
            // project, so the read is recorded for the configure stamp; issue
            // 2957 — as SCANNED, since the catalog reads every descriptor it
            // finds: the one a board key resolves to is promoted by
            // `resolve_deploy`.
            let text = crate::configure_stamp::read_scanned(&descriptor_path)
                .map_err(|e| BoardLoadError::Io(descriptor_path.clone(), e))?;
            let file = BoardFile::parse_resolving(&text, families)
                .map_err(|e| BoardLoadError::Parse(descriptor_path.clone(), e))?;
            // Workspace-relative, forward slashes — it goes into a COMMITTED
            // generated header, so an absolute host path would be drift the
            // moment anyone else regenerates it. (Extra roots: absolute, see
            // `load_with_extra`.)
            let rel = match rel_base {
                Some(ws) => descriptor_path
                    .strip_prefix(ws)
                    .unwrap_or(&descriptor_path)
                    .components()
                    .map(|c| c.as_os_str().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join("/"),
                None => descriptor_path.display().to_string(),
            };
            let found_in = match rel_base {
                Some(_) => "in-tree".to_string(),
                None => root.display().to_string(),
            };
            for mut b in file.with_inferred_targets() {
                check_host_cores(&b, &descriptor_path)?;
                b.source = Some(rel.clone());
                b.root = Some(found_in.clone());
                descriptors.push(resolve_board_dir(b, &dir, rel_base));
            }
        }
        Ok(())
    }
    /// A catalog over descriptors already in memory (tests, and callers that
    /// built them some other way).
    pub fn from_descriptors(descriptors: Vec<BoardDescriptor>) -> Self {
        Self {
            descriptors,
            roots: Vec::new(),
        }
    }

    /// Where the descriptors were looked for, in search order.
    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    /// Every board key a descriptor claims, sorted, once each.
    pub fn keys(&self) -> Vec<&str> {
        let mut known: Vec<&str> = self
            .descriptors
            .iter()
            .flat_map(|d| d.names.iter().map(String::as_str))
            .collect();
        known.sort_unstable();
        known.dedup();
        known
    }

    /// The refusal for a board key no descriptor claims (NROS-0002, RFC-0135
    /// D8): the keys nearest to it, and every place a descriptor was looked
    /// for. Switching boards is where a misspelled key happens, so the reader
    /// gets the likely fix first rather than the whole list. `what` says what
    /// named the key (`` `[image.talker] board = "acme"` ``).
    pub fn unknown_board(&self, what: &str, board: &str) -> crate::diag::Refusal {
        use crate::diag::{Diag, DiagExt};
        let keys = self.keys();
        let near = crate::cmd::frame::nearest(board, keys.iter().copied(), 3);
        let mut help = if near.is_empty() {
            format!(
                "no board key is close to `{board}`; `nros board list` names all {}",
                keys.len()
            )
        } else {
            format!(
                "did you mean {}? (`nros board list` names all {})",
                near.iter()
                    .map(|k| format!("`{k}`"))
                    .collect::<Vec<_>>()
                    .join(", "),
                keys.len()
            )
        };
        if !self.roots.is_empty() {
            help.push_str("; searched: ");
            help.push_str(&self.roots.join(", "));
        }
        help.push_str(". An out-of-tree board's root goes on `$NROS_EXTRA_BOARD_PATH`.");
        Diag::BoardUnknown
            .refusal(format_args!("{what} matches no board"))
            .help(help)
    }

    pub fn descriptors(&self) -> &[BoardDescriptor] {
        &self.descriptors
    }

    /// Resolve a `(board, target)` pair to its descriptor.
    ///
    /// A board name may be claimed by two descriptors (e.g. `threadx` →
    /// `threadx-riscv64` vs `threadx-linux`); the one whose `target_contains`
    /// matches the requested target wins, else the unconstrained one. As a last
    /// resort an unknown board on a `*-linux*` target resolves to `posix`
    /// (mirrors the old `target.contains("linux")` fallback).
    pub fn resolve(&self, board: &str, target: &str) -> Option<&BoardDescriptor> {
        let named: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| d.answers_to(board))
            .collect();
        if !named.is_empty() {
            // Prefer a target-qualified match, then the unconstrained one.
            return named
                .iter()
                .find(|d| {
                    d.disambiguate_by_target
                        .as_ref()
                        .is_some_and(|sub| target.contains(sub.as_str()))
                })
                .or_else(|| named.iter().find(|d| d.disambiguate_by_target.is_none()))
                .copied();
        }
        if target.contains("linux") {
            return self
                .descriptors
                .iter()
                .find(|d| d.platform == PlatformKind::Posix);
        }
        None
    }

    /// phase-341 W2 — resolve a leaf's `[package.metadata.nros.entry] deploy`
    /// token to the descriptor whose `cargo_config` governs that leaf's link.
    ///
    /// [`resolve`] cannot serve here: it takes a `(board, target)` pair and the
    /// target is exactly what the projection is trying to *derive*. Two rules,
    /// in order, each requiring a UNIQUE hit:
    ///
    /// 1. **`names`** — the board's own name/alias list. This is what separates
    ///    the two descriptors that share a triple *and* a platform:
    ///    `nuttx` (armv7a) vs `nuttx-riscv` (riscv32imac) are one `names` entry
    ///    apart, and `target_contains` — [`resolve`]'s discriminator — is
    ///    useless without a target to test it against.
    /// 2. **`platform`** — the mapping
    ///    the retired `check-board-cargo-config-applied` gate used (it matched a
    ///    leaf's `deploy` against each `platform = "…"`). Reached only when no
    ///    board CLAIMS the name, and only when exactly one board declares that
    ///    platform — `nuttx` is declared by two, so a deploy token that reached
    ///    this rule for it is ambiguous rather than "the first one".
    ///
    /// A retired board key (`nros_entry_lower::RETIRED_BOARD_KEYS`: `native`,
    /// `posix`) is `Unknown` before either rule runs — `posix` is a platform,
    /// and rule 2 once answered it with the host board (phase-500 W5).
    ///
    /// Anything else is [`DeployResolution::Unknown`] / `Ambiguous`, and the
    /// caller must write NOTHING. A projection carrying the wrong board's link
    /// args is worse than no projection: the hand-mirrored block it would
    /// shadow is at least the block that links today (issue 0440).
    pub fn resolve_deploy(&self, deploy: &str) -> DeployResolution<'_> {
        // Issue 2957 — the descriptor a key resolves to is a content input of
        // the configure that asked, not just a file the catalog scanned.
        fn resolved(d: &BoardDescriptor) -> &BoardDescriptor {
            if let Some(src) = d.source.as_deref() {
                crate::configure_stamp::mark_resolved(src);
            }
            d
        }
        // phase-500 W5 — a retired board key (`native`, and `posix`, the
        // platform) resolves to NOTHING, ahead of every rule below: the
        // platform rule answered `posix` with the host board, an alias for a
        // board whose one name is `linux`. Callers that refuse an `Unknown`
        // ask `nros_entry_lower::retired_board_key_hint` for the text.
        if nros_entry_lower::retired_board_key_hint(deploy).is_some() {
            return DeployResolution::Unknown;
        }
        let by_name: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| d.answers_to(deploy))
            .collect();
        match by_name.len() {
            1 => return DeployResolution::Board(resolved(by_name[0])),
            0 => {}
            _ => return DeployResolution::Ambiguous(descriptor_labels(&by_name)),
        }
        // issue 0606 — the DIRECTORY is an alias, stated here once.
        //
        // `[deploy.*].board` and a descriptor's `names` grew apart: the field
        // carries the DOWNSTREAM ecosystem's board id (Zephyr's
        // `native_sim/native/64`, PlatformIO's `esp32dev`, NuttX's
        // `qemu-armv7a-nsh`), while `names` is what nano-ros calls the board.
        // Most values happen to be in both. Where they were not, three
        // consumers each grew their own directory fallback — the site-config
        // gate, `board-facts`, and the standalone-leaf path — which is three
        // opinions about what a board is called. This is the one rule they now
        // share. A downstream id answers through `answers_to` (a Zephyr
        // descriptor's `[board.zephyr] west_board`, issue 1519) or through
        // `names` for the ecosystems that have no typed field for it.
        let by_dir: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| {
                d.directory_alias()
                    .is_some_and(|a| a.eq_ignore_ascii_case(deploy))
            })
            .collect();
        match by_dir.len() {
            1 => return DeployResolution::Board(resolved(by_dir[0])),
            0 => {}
            _ => return DeployResolution::Ambiguous(descriptor_labels(&by_dir)),
        }
        let by_platform: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| d.platform.kebab().eq_ignore_ascii_case(deploy))
            .collect();
        match by_platform.len() {
            1 => DeployResolution::Board(resolved(by_platform[0])),
            0 => DeployResolution::Unknown,
            _ => DeployResolution::Ambiguous(descriptor_labels(&by_platform)),
        }
    }
}

/// Human-readable identity of each candidate, for an ambiguity diagnostic.
fn descriptor_labels(candidates: &[&BoardDescriptor]) -> Vec<String> {
    candidates
        .iter()
        .map(|d| match &d.source {
            Some(src) => format!("{} ({src})", d.names.join("/")),
            None => d.names.join("/"),
        })
        .collect()
}

/// Outcome of [`BoardCatalog::resolve_deploy`].
#[derive(Debug)]
pub enum DeployResolution<'a> {
    /// Exactly one descriptor claims this deploy token.
    Board(&'a BoardDescriptor),
    /// No descriptor claims it (e.g. a deploy key known only to
    /// `nros_orchestration_ir::board_path_for`, or an out-of-tree board).
    Unknown,
    /// Several descriptors claim it and nothing here can choose between them.
    Ambiguous(Vec<String>),
}

/// phase-517 W3 — what `nros setup` provisions for a board word.
///
/// An image names its board by any of the descriptor's `names` aliases
/// (`baremetal`, `freertos`, `nuttx`, …); `nros setup` provisions by the
/// index's `[board.*]` keys (`mps2-an385-baremetal`, …). Those were two
/// vocabularies with nothing joining them, so `nros setup --workspace` printed
/// "not an index board key" for most images and the user had to find the key by
/// hand. This is the one join, asked by `nros setup <board>`, `nros setup
/// --workspace` and `nros build`'s preflight alike.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupBoard {
    /// The word IS an index key.
    Key(String),
    /// The word is a descriptor alias; `key` is the index board it provisions.
    Alias { key: String, descriptor: String },
}

impl SetupBoard {
    pub fn key(&self) -> &str {
        match self {
            SetupBoard::Key(k) | SetupBoard::Alias { key: k, .. } => k,
        }
    }
}

impl BoardDescriptor {
    /// The index `[board.*]` key this descriptor provisions through, DERIVED —
    /// the descriptor states no extra field (its schema is
    /// `deny_unknown_fields` and read by several parsers):
    ///
    /// 1. its `cmake_module`, when that is an index key (nine boards: the
    ///    module stem and the setup key are one name);
    /// 2. else one of its `names` that is an index key (`linux`, `zephyr`,
    ///    `fvp-aemv8r-smp`);
    /// 3. else the index key spelled like its PLATFORM (`zephyr`): a Zephyr
    ///    board is provisioned by the Zephyr workspace whatever its silicon.
    ///
    /// `None` when none applies — the caller refuses rather than guessing.
    pub fn setup_key(&self, is_index_key: &dyn Fn(&str) -> bool) -> Option<String> {
        if let Some(m) = self.cmake_module.as_deref()
            && is_index_key(m)
        {
            return Some(m.to_string());
        }
        if let Some(n) = self.names.iter().find(|n| is_index_key(n)) {
            return Some(n.clone());
        }
        let platform = self.platform.kebab();
        is_index_key(platform).then(|| platform.to_string())
    }
}

impl BoardDescriptor {
    /// The board's own unambiguous name — what `nros new` writes as an image's
    /// `board` (phase-517 W2): its `cmake_module` (the module stem, which is
    /// also its `nros setup` key — rule 1 of [`Self::setup_key`] — and a word
    /// it [answers to](Self::answers_to)), else its first name.
    ///
    /// Not an alias such as `freertos`: an alias that spells a PLATFORM reads
    /// as that platform to anyone who meets it later, and `threadx` names two
    /// boards.
    #[must_use]
    pub fn canonical_name(&self) -> &str {
        self.cmake_module
            .as_deref()
            .or_else(|| self.names.first().map(String::as_str))
            .unwrap_or_default()
    }
}

impl BoardCatalog {
    /// The boards a `--platform <platform>` word could mean: the platform's
    /// boards that answer to the word itself when any do (`freertos` →
    /// `mps2-an385-freertos`), else every board of the platform (`threadx` →
    /// `rv-virt-threadx`, `threadx-linux`). [`Self::default_board_for_platform`]
    /// is this list when it has one entry.
    pub fn boards_for_platform(&self, platform: &str) -> Vec<&BoardDescriptor> {
        let on_platform: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| d.platform.cmake_deploy() == Some(platform))
            .collect();
        let named: Vec<&BoardDescriptor> = on_platform
            .iter()
            .copied()
            .filter(|d| d.answers_to(platform))
            .collect();
        if named.is_empty() { on_platform } else { named }
    }

    /// The board `nros new --platform <platform>` scaffolds for when no
    /// `--board` is given (phase-517 W2) — DERIVED, never a table: among the
    /// descriptors whose C/C++ platform ([`PlatformKind::cmake_deploy`]) is
    /// `platform`, the one that answers to the platform word itself
    /// (`freertos` names `mps2-an385-freertos`), else the only one there is.
    ///
    /// Several candidates are a refusal naming each one's
    /// [`BoardDescriptor::canonical_name`]: `threadx` is a name of both the
    /// Linux simulator and the qemu-riscv64 board, and picking one would be a
    /// guess the user has to discover.
    pub fn default_board_for_platform(&self, platform: &str) -> Result<&BoardDescriptor, String> {
        let candidates = self.boards_for_platform(platform);
        match candidates.as_slice() {
            [d] => Ok(d),
            [] => Err(format!(
                "no board descriptor is a `{platform}` board, so there is no default board \
                 to scaffold for"
            )),
            many => {
                let mut names: Vec<&str> = many.iter().map(|d| d.canonical_name()).collect();
                names.sort_unstable();
                Err(format!(
                    "`{platform}` names {} boards: {} — pass `--board <one of them>`",
                    names.len(),
                    names
                        .iter()
                        .map(|n| format!("`{n}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                ))
            }
        }
    }

    /// Resolve a board word to the index key `nros setup` provisions — see
    /// [`SetupBoard`]. An index key answers itself; otherwise the word must
    /// name exactly one descriptor (or several that agree on one key), and that
    /// descriptor must reach an index key. Every refusal says which.
    pub fn setup_board(
        &self,
        word: &str,
        is_index_key: &dyn Fn(&str) -> bool,
    ) -> Result<SetupBoard, String> {
        if is_index_key(word) {
            return Ok(SetupBoard::Key(word.to_string()));
        }
        if let Some(hint) = nros_entry_lower::retired_board_key_hint(word) {
            return Err(hint.to_string());
        }
        let named: Vec<&BoardDescriptor> = self
            .descriptors
            .iter()
            .filter(|d| d.answers_to(word))
            .collect();
        if named.is_empty() {
            return Err(format!(
                "`{word}` is neither an index board key nor a name any board descriptor answers to"
            ));
        }
        let mut keys: Vec<(String, &BoardDescriptor)> = Vec::new();
        for d in &named {
            match d.setup_key(is_index_key) {
                Some(k) => keys.push((k, d)),
                None => {
                    return Err(format!(
                        "board `{word}` ({}) reaches no index board key: its cmake_module, \
                         names and platform name none of the index's [board.*] entries. \
                         State what it needs in its nros-board.toml as \
                         `[board.provisioning] tools = [<index package>, ...]`",
                        descriptor_labels(&[d]).join(", ")
                    ));
                }
            }
        }
        keys.sort_by(|a, b| a.0.cmp(&b.0));
        keys.dedup_by(|a, b| a.0 == b.0);
        match keys.as_slice() {
            [(key, d)] => Ok(SetupBoard::Alias {
                key: key.clone(),
                descriptor: d.names.first().cloned().unwrap_or_default(),
            }),
            _ => Err(format!(
                "board `{word}` is ambiguous for setup: it names {} — use one of the keys",
                keys.iter()
                    .map(|(k, d)| format!("`{k}` ({})", d.names.join("/")))
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

/// Error loading or parsing board descriptors.
#[derive(Debug)]
pub enum BoardLoadError {
    Io(std::path::PathBuf, std::io::Error),
    Parse(std::path::PathBuf, toml::de::Error),
    /// A descriptor with no sibling `package.xml` announcing a board
    /// (RFC-0064 R5 D5). Its own variant rather than an `Io` so the message can
    /// say what to write, not merely that a file was missing.
    Unannounced {
        descriptor: std::path::PathBuf,
        package_xml: std::path::PathBuf,
    },
    // GitHub #6307.
    /// `cores = "host"` on a board other than the host board.
    HostCoresOffHost {
        descriptor: std::path::PathBuf,
        board: String,
    },
}

impl std::fmt::Display for BoardLoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BoardLoadError::Io(path, e) => write!(f, "reading {}: {e}", path.display()),
            BoardLoadError::Parse(path, e) => write!(f, "parsing {}: {e}", path.display()),
            BoardLoadError::HostCoresOffHost { descriptor, board } => write!(
                f,
                "{}: board `{board}` states `[board.sched] cores = \"host\"`, which only the \
                 host board `{HOST_BOARD}` may: its machine decides the count. State the number \
                 of cores one image's kernel schedules on `{board}`",
                descriptor.display()
            ),
            BoardLoadError::Unannounced {
                descriptor,
                package_xml,
            } => write!(
                f,
                "{} has no sibling package.xml announcing a board.\n  \
                 A provider says what it IS in package.xml and what it LOWERS TO \
                 in the descriptor; with only the second half it is invisible to \
                 `provider_scan`.\n  \
                 Write {} with:\n    \
                 <export><nano_ros_provides kind=\"board\" name=\"...\"/></export>\n  \
                 naming the descriptor's `names`, canonical first.",
                descriptor.display(),
                package_xml.display()
            ),
        }
    }
}

impl std::error::Error for BoardLoadError {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 3049 -- every platform but `stm32` has a family, through the one
    /// mapping the macro shares (`nros_entry_lower::family_for_platform`).
    #[test]
    fn every_platform_kind_but_stm32_has_a_family() {
        use nros_entry_lower::BoardFamily as F;
        for (k, want) in [
            (PlatformKind::Posix, Some(F::Linux)),
            (PlatformKind::Freertos, Some(F::Freertos)),
            (PlatformKind::Zephyr, Some(F::Zephyr)),
            (PlatformKind::Nuttx, Some(F::Nuttx)),
            (PlatformKind::ThreadxLinux, Some(F::Threadx)),
            (PlatformKind::ThreadxRiscv64, Some(F::Threadx)),
            (PlatformKind::BareMetal, Some(F::Baremetal)),
            (PlatformKind::Stm32, None),
        ] {
            assert_eq!(k.board_family(), want, "{k:?}");
        }
    }

    // ── phase-351 W4 — supported_netstacks ────────────────────────────────

    fn board_with(stacks: &[&str]) -> BoardDescriptor {
        let mut d: BoardDescriptor = toml::from_str::<BoardFile>(STM32_TOML)
            .expect("fixture parses")
            .boards
            .remove(0);
        d.supported_netstacks = stacks.iter().map(|s| s.to_string()).collect();
        d
    }

    /// No request takes the board's FIRST declared stack — which is why the
    /// list is ordered rather than a set.
    #[test]
    fn unrequested_netstack_takes_the_boards_default() {
        assert_eq!(
            board_with(&["lwip", "freertos_plus_tcp"])
                .resolve_netstack(None)
                .unwrap(),
            Some("lwip")
        );
    }

    #[test]
    fn a_supported_netstack_resolves_to_itself() {
        assert_eq!(
            board_with(&["lwip", "freertos_plus_tcp"])
                .resolve_netstack(Some("freertos_plus_tcp"))
                .unwrap(),
            Some("freertos_plus_tcp")
        );
    }

    /// The error must NAME the domain — a refusal that does not say what is
    /// available just moves the guessing.
    #[test]
    fn an_unsupported_netstack_lists_what_is_supported() {
        let err = board_with(&["netxduo"])
            .resolve_netstack(Some("lwip"))
            .expect_err("lwip is not in the board's table");
        let msg = err.to_string();
        assert!(msg.contains("netxduo"), "{msg}");
        assert!(msg.contains("lwip"), "{msg}");
    }

    /// A board that declares none makes no choice, so naming one is an error
    /// rather than a silent no-op: the deploy would otherwise believe it had
    /// selected something.
    #[test]
    fn naming_a_netstack_on_a_board_that_has_none_is_refused() {
        let err = board_with(&[])
            .resolve_netstack(Some("lwip"))
            .expect_err("a board with no table cannot honour a request");
        assert!(err.to_string().contains("owns the stack"), "{err}");
        assert_eq!(board_with(&[]).resolve_netstack(None).unwrap(), None);
    }

    /// The SHIPPED descriptors, so the declarations cannot rot: each board that
    /// claims a stack must resolve it, and the empties must refuse.
    #[test]
    fn shipped_boards_declare_a_resolvable_domain() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            // packages/cli/nros-cli-core -> cli -> packages -> repo root
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        // No `Err(_) => return` escape: this test asserts about the SHIPPED
        // descriptors, so a catalog it cannot load is a failure, not a reason
        // to report green having checked nothing (issue 0571's shape).
        let catalog = BoardCatalog::load(&root)
            .unwrap_or_else(|e| panic!("shipped board catalog under {}: {e}", root.display()));
        let mut checked = 0;
        for d in catalog.descriptors() {
            for want in &d.supported_netstacks {
                assert_eq!(
                    d.resolve_netstack(Some(want)).unwrap(),
                    Some(want.as_str()),
                    "board {:?} does not resolve its own declared stack",
                    d.names
                );
                checked += 1;
            }
            assert!(
                d.resolve_netstack(None).is_ok(),
                "board {:?} cannot resolve its default",
                d.names
            );
        }
        assert!(checked > 0, "no shipped board declares a netstack");
    }

    /// phase-484 W4 — board names match case-insensitively (`answers_to`), so
    /// two aliases of ONE board that differ only by case are one alias written
    /// twice; and two DIFFERENT boards claiming such a pair would be an
    /// ambiguity no lookup can split.
    #[test]
    fn no_board_carries_two_names_that_differ_only_by_case() {
        let catalog = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let mut bad = Vec::new();
        for d in catalog.descriptors() {
            let mut seen: Vec<String> = Vec::new();
            for n in &d.names {
                let low = n.to_ascii_lowercase();
                if seen.contains(&low) {
                    bad.push(format!(
                        "{} names {n:?} twice (ignoring case)",
                        d.source.as_deref().unwrap_or("?")
                    ));
                }
                seen.push(low);
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// RFC-0111 D2 (phase-562 W1) -- a descriptor with no `frameworks` key
    /// boots `owned-spin` only; a stated list is kept in order (first = the
    /// default) with its `entry_types`; a mistyped key is refused.
    #[test]
    fn frameworks_default_to_owned_spin_and_keep_their_order() {
        let plain = board_with(&[]);
        assert!(plain.frameworks.is_empty());
        assert_eq!(plain.bootable_frameworks(), vec!["owned-spin"]);
        let two = STM32_TOML.replacen(
            "[[board]]\n",
            "[[board]]\nframeworks = [\"owned-spin\", \"rtic\"]\n\
             entry_types = { owned-spin = \"Plain\", rtic = \"Rtic\" }\n",
            1,
        );
        let d = toml::from_str::<BoardFile>(&two)
            .expect("parses")
            .boards
            .remove(0);
        assert_eq!(d.bootable_frameworks(), vec!["owned-spin", "rtic"]);
        assert_eq!(d.entry_types.get("rtic").map(String::as_str), Some("Rtic"));
        let typo = STM32_TOML.replacen("[[board]]\n", "[[board]]\nframework = \"rtic\"\n", 1);
        assert!(
            toml::from_str::<BoardFile>(&typo).is_err(),
            "deny_unknown_fields"
        );
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        for d in cat.descriptors() {
            assert!(
                !d.bootable_frameworks().is_empty(),
                "{} boots no framework",
                d.source.as_deref().unwrap_or("?")
            );
        }
    }

    // GitHub #6307 -- manager ruling 2026-12-23.
    /// `cores = "host"` parses, and loads only on the host board's own
    /// descriptor; any other board that states it is refused by name.
    #[test]
    fn only_the_host_board_may_leave_its_cores_to_the_host() {
        let sched: BoardSched = toml::from_str("cores = \"host\"").expect("parse");
        assert_eq!(sched.cores, Some(CoreCount::Host));
        assert!(toml::from_str::<BoardSched>("cores = \"many\"").is_err());
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let host = cat
            .resolve(HOST_BOARD, "x86_64-unknown-linux-gnu")
            .expect("the host board");
        assert_eq!(host.sched.and_then(|s| s.cores), Some(CoreCount::Host));

        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("vendor-board");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("nros-board.toml"),
            "[[board]]\nnames = [\"vendor-r5f\"]\nplatform = \"freertos\"\n\
             toolchain = \"stable\"\nentry_kind = \"board-run\"\n\
             supported_netstacks = []\n[board.sched]\ncores = \"host\"\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("package.xml"),
            "<package format=\"3\"><name>vendor_board</name><version>0.1.0</version>\
             <description>d</description><maintainer email=\"a@b.c\">a</maintainer>\
             <license>Apache-2.0</license><export>\
             <nano_ros_provides kind=\"board\" name=\"vendor-r5f\"/></export></package>",
        )
        .unwrap();
        let why = BoardCatalog::load_with_packages(&repo_root_for_tests(), &[dir])
            .expect_err("a vendor board cannot leave its cores to the host")
            .to_string();
        assert!(
            why.contains("`vendor-r5f`") && why.contains("only the host board"),
            "{why}"
        );
    }

    /// `[board.sched] cores` is a positive count; zero is refused at parse.
    #[test]
    fn a_board_states_its_scheduling_cores() {
        let sched: BoardSched = toml::from_str("cores = 2").expect("parse");
        assert_eq!(sched.cores.and_then(CoreCount::count), Some(2));
        assert!(toml::from_str::<BoardSched>("cores = 0").is_err());
        assert!(
            toml::from_str::<BoardSched>("core = 2").is_err(),
            "deny_unknown_fields"
        );
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let stated: Vec<(String, u16)> = cat
            .descriptors()
            .iter()
            .filter_map(|d| {
                let n = d.sched.and_then(|s| s.cores)?.count()?;
                Some((d.names.first().cloned().unwrap_or_default(), n))
            })
            .collect();
        for (board, want) in [("qemu-cortex-a53", 2), ("fvp-aemv8r-smp", 4)] {
            assert!(
                stated.iter().any(|(b, n)| b == board && *n == want),
                "{board} should state {want} cores: {stated:?}"
            );
        }
    }

    // GitHub #6307: an image whose core count nobody states cannot say whether
    // other cores slow it down.
    /// Every in-tree board states its scheduling cores, but for the few whose
    /// number nobody can state; each says why in its descriptor.
    #[test]
    fn every_in_tree_board_states_its_cores_or_says_why_not() {
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let mut unstated: Vec<&str> = cat
            .descriptors()
            .iter()
            .filter(|d| d.sched.and_then(|s| s.cores).is_none())
            .filter_map(|d| d.names.first().map(String::as_str))
            .collect();
        unstated.sort_unstable();
        // GitHub #6307: the host board states `cores = "host"`.
        assert_eq!(
            unstated,
            ["linux-aarch64-musl", "nuttx", "s32z270-freertos-rtd"]
        );
    }

    // GitHub #7058.
    /// Every FreeRTOS and ThreadX board in the tree states its kernel's
    /// priority count, so none of their images is built on an assumption, and
    /// it is the count the priority plan describes (which
    /// `check-sched-task-priority-plan` holds to the kernel headers).
    #[test]
    fn every_board_that_configures_its_kernels_priorities_states_them() {
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let mut seen = 0;
        for d in cat.descriptors() {
            let key = d.platform.sched_task_rtos_key();
            if !matches!(key, "freertos" | "threadx") {
                continue;
            }
            seen += 1;
            let top = nros_orchestration_ir::priority_plan::PriorityPlan::for_target(key)
                .range
                .hi;
            assert_eq!(
                d.sched
                    .and_then(|s| s.priorities)
                    .map(|n| i64::from(n.get())),
                Some(top + 1),
                "{:?}",
                d.names
            );
        }
        assert!(seen >= 7, "only {seen} FreeRTOS and ThreadX boards");
    }

    /// An emulator's core count is never a source of the scheduling count,
    /// only a check on it: an in-tree board whose emulator offers fewer cores
    /// than `[board.sched] cores` would run images on fewer cores than they
    /// were placed for.
    #[test]
    fn no_in_tree_emulator_offers_fewer_cores_than_its_board() {
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        for d in cat.descriptors().iter() {
            let board = d.sched.and_then(|s| s.cores).and_then(CoreCount::count);
            let emulator = d
                .run
                .as_ref()
                .and_then(|r| r.qemu.as_ref())
                .and_then(|q| q.smp.as_deref())
                .and_then(qemu_smp_cpus);
            if let Some(why) = nros_orchestration_ir::cores::emulator_offers_fewer(board, emulator)
            {
                panic!("{}: {why}", d.source.as_deref().unwrap_or("?"));
            }
        }
        assert_eq!(qemu_smp_cpus("cpus=2"), Some(2));
        assert_eq!(qemu_smp_cpus("4,sockets=1"), Some(4));
        assert_eq!(qemu_smp_cpus("sockets=1"), None);
    }

    /// The CPU count of a QEMU `-smp` value: `N`, or `cpus=N` among its
    /// options.
    fn qemu_smp_cpus(smp: &str) -> Option<u16> {
        smp.split(',').find_map(|part| {
            let v = part.strip_prefix("cpus=").unwrap_or(part);
            v.parse().ok()
        })
    }

    #[test]
    fn a_board_name_matches_whatever_its_case() {
        let catalog = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        for spelling in ["mps2-an385-freertos", "MPS2-AN385-FreeRTOS"] {
            assert!(
                matches!(catalog.resolve_deploy(spelling), DeployResolution::Board(_)),
                "{spelling} did not resolve"
            );
        }
    }

    // ── phase-517 W3 — one board vocabulary from image to setup ─────────

    fn real_index() -> crate::orchestration::sdk_index::SdkIndex {
        crate::orchestration::sdk_index::SdkIndex::load(
            &repo_root_for_tests().join("nros-sdk-index.toml"),
        )
        .expect("load nros-sdk-index.toml")
    }

    #[test]
    fn an_image_board_alias_resolves_to_its_setup_key() {
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        let index = real_index();
        let is_key = |k: &str| index.board.contains_key(k);
        let key = |w: &str| cat.setup_board(w, &is_key).map(|b| b.key().to_string());
        assert_eq!(key("baremetal").as_deref(), Ok("mps2-an385-baremetal"));
        // issue 2063 — the emulator-named alias is refused, naming the board.
        let e = key("qemu-mps2-an385").expect_err("retired alias");
        assert!(e.contains("write `mps2-an385-baremetal`"), "{e}");
        // issue 2101 — likewise for the RISC-V ThreadX board.
        let e = key("threadx-qemu-riscv64").expect_err("retired alias");
        assert!(e.contains("write `rv-virt-threadx`"), "{e}");
        assert_eq!(key("threadx-riscv64").as_deref(), Ok("rv-virt-threadx"));
        assert_eq!(
            key("rtic-mps2-an385").as_deref(),
            Ok("mps2-an385-baremetal")
        );
        assert_eq!(key("freertos").as_deref(), Ok("mps2-an385-freertos"));
        assert_eq!(key("nuttx").as_deref(), Ok("qemu-armv7a-nuttx"));
        assert_eq!(key("nuttx-riscv").as_deref(), Ok("rv-virt-nuttx"));
        assert_eq!(key("qemu-cortex-a53").as_deref(), Ok("zephyr"));
        assert_eq!(
            cat.setup_board("linux", &is_key),
            Ok(SetupBoard::Key("linux".to_string()))
        );
        // Two descriptors answer to `threadx` and reach two keys: refused,
        // naming both, never the first one found.
        let err = key("threadx").expect_err("threadx is ambiguous");
        assert!(
            err.contains("threadx-linux") && err.contains("rv-virt-threadx"),
            "{err}"
        );
        assert!(
            key("native").is_err(),
            "a retired board word must not resolve"
        );
        assert!(
            key("stm32f4").is_err(),
            "a word no descriptor answers to must not resolve"
        );
    }

    /// The gate, both directions: every `[image.*] board` a tracked
    /// `system.toml` names reaches an index key through the same join
    /// `nros setup` uses, and every index board key is reached by some
    /// descriptor (an unreachable key is provisioning nothing builds for).
    #[test]
    fn every_image_board_reaches_an_index_key_and_every_key_is_reached() {
        let root = repo_root_for_tests();
        // RFC-0135 D2 -- a tracked board package outside `packages/boards/`
        // (the out-of-tree fixture) is reached as the build reaches it, as an
        // extra root; its images are provisioned from the board's own
        // definition, never an index row, so they are not asked to join one.
        let outside: Vec<PathBuf> =
            std::fs::read_to_string(root.join(".config/fixture-board-roots.txt"))
                .expect("the tracked fixture board roots")
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(|l| root.join(l))
                .collect();
        let cat = BoardCatalog::load_with_extra(&root, &outside).expect("load catalog");
        let index = real_index();
        let is_key = |k: &str| index.board.contains_key(k);
        let board_package_elsewhere = |word: &str| {
            cat.descriptors().iter().any(|d| {
                d.answers_to(word)
                    && d.source
                        .as_deref()
                        .is_some_and(|s| Path::new(s).is_absolute())
            })
        };

        let listed = crate::source_stamp::nros_git_command("git")
            .arg("-C")
            .arg(&root)
            .args(["ls-files", "--", "*system.toml"])
            .output()
            .expect("git ls-files");
        let mut bad = Vec::new();
        let mut seen = 0usize;
        for rel in String::from_utf8_lossy(&listed.stdout).lines() {
            let Ok(raw) = std::fs::read_to_string(root.join(rel)) else {
                continue;
            };
            let Ok(doc) = raw.parse::<toml::Table>() else {
                continue;
            };
            let Some(images) = doc.get("image").and_then(|v| v.as_table()) else {
                continue;
            };
            for (id, img) in images {
                let Some(board) = img.get("board").and_then(|b| b.as_str()) else {
                    continue;
                };
                seen += 1;
                if board_package_elsewhere(board) {
                    continue;
                }
                if let Err(why) = cat.setup_board(board, &is_key) {
                    bad.push(format!("{rel} [image.{id}] board = \"{board}\": {why}"));
                }
            }
        }
        assert!(
            seen > 20,
            "the scan found only {seen} image boards; it is not reading the tree"
        );

        let reached: std::collections::BTreeSet<String> = cat
            .descriptors()
            .iter()
            .filter_map(|d| d.setup_key(&is_key))
            .collect();
        for k in index.board.keys() {
            if !reached.contains(k) {
                bad.push(format!(
                    "index [board.{k}] is reached by no board descriptor"
                ));
            }
        }
        assert!(
            bad.is_empty(),
            "board vocabulary does not join:\n  {}",
            bad.join("\n  ")
        );
    }

    // ── NROS_EXTRA_BOARD_PATH — out-of-tree board roots ──────────────────

    fn repo_root_for_tests() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// A descriptor in an extra root joins the catalog, resolves by name,
    /// and carries an ABSOLUTE source (out-of-tree paths are consumer-local,
    /// never committed nano-ros artifacts — see `load_with_extra`).
    /// Write the `package.xml` a board package must carry (RFC-0064 R5 D5).
    ///
    /// Carries a COMMENT mentioning the tag, because every real board
    /// `package.xml` in this tree does and issue 0516 is about a scan that
    /// counts the documentation as the declaration.
    fn write_board_package_xml(dir: &Path, names: &[&str]) {
        let tags: String = names
            .iter()
            .map(|n| format!("    <nano_ros_provides kind=\"board\" name=\"{n}\"/>\n"))
            .collect();
        std::fs::write(
            dir.join("package.xml"),
            format!(
                "<?xml version=\"1.0\"?>\n<package format=\"3\">\n  <export>\n\
                 <!-- e.g. <nano_ros_provides kind=\"board\" name=\"documented\"/> -->\n\
                 {tags}  </export>\n</package>\n"
            ),
        )
        .unwrap();
    }

    /// A workspace board package that is ALSO on `$NROS_EXTRA_BOARD_PATH` is one
    /// board, not two: before, every image naming it was refused as ambiguous,
    /// both candidates citing the same `nros-board.toml`.
    #[test]
    fn a_package_also_on_the_extra_path_is_one_board() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let pkg = tmp.path().join("twice_board");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("nros-board.toml"),
            STM32_TOML.replace("stm32f4\"", "twicex\""),
        )
        .unwrap();
        write_board_package_xml(&pkg, &["twicex"]);

        let catalog = BoardCatalog::load_with_packages_and_extra(
            &repo_root_for_tests(),
            std::slice::from_ref(&pkg),
            std::slice::from_ref(&pkg),
        )
        .expect("loads");
        let claims = catalog
            .descriptors
            .iter()
            .filter(|d| d.names.iter().any(|n| n == "twicex"))
            .count();
        assert_eq!(claims, 1, "one descriptor file is one board");
    }

    #[test]
    fn a_descriptor_with_no_announcement_is_refused() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let crate_dir = tmp.path().join("nros-board-silentx");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(
            crate_dir.join("nros-board.toml"),
            STM32_TOML.replace("stm32f4\"", "silentx\""),
        )
        .unwrap();

        let err =
            BoardCatalog::load_with_extra(&repo_root_for_tests(), &[tmp.path().to_path_buf()])
                .expect_err("a descriptor with no package.xml must not resolve");
        assert!(
            matches!(err, BoardLoadError::Unannounced { .. }),
            "expected Unannounced, got {err:?}"
        );
        let msg = err.to_string();
        assert!(
            msg.contains("package.xml") && msg.contains("nano_ros_provides"),
            "the message must say what to write; got {msg}"
        );
    }

    #[test]
    fn a_commented_out_announcement_does_not_count() {
        // Issue 0516's rule, applied here: every board package.xml in this tree
        // documents the tag in a comment, so a check that cannot tell a comment
        // from a declaration passes on a file announcing nothing.
        let tmp = tempfile::tempdir().expect("tempdir");
        let crate_dir = tmp.path().join("nros-board-commentedx");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(
            crate_dir.join("nros-board.toml"),
            STM32_TOML.replace("stm32f4\"", "commentedx\""),
        )
        .unwrap();
        std::fs::write(
            crate_dir.join("package.xml"),
            "<package><export>\n<!-- <nano_ros_provides kind=\"board\" name=\"commentedx\"/> -->\n</export></package>",
        )
        .unwrap();

        let err =
            BoardCatalog::load_with_extra(&repo_root_for_tests(), &[tmp.path().to_path_buf()])
                .expect_err("a commented-out announcement must not satisfy D5");
        assert!(
            matches!(err, BoardLoadError::Unannounced { .. }),
            "got {err:?}"
        );
    }

    /// A bundle board one level deeper than the old walk reached.
    ///
    /// The depth is the point: before RFC-0064 R5 D2 this descriptor was
    /// invisible, and `fvp-aemv8r-smp` only resolved because
    /// ~~`attach_bundle_aliases`~~ read its `board.cmake` and pushed the name onto
    /// the family descriptor as an alias.
    #[test]
    fn a_bundle_board_one_level_deeper_is_found() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let bundle = tmp.path().join("nros-board-familyx/boards/deepx");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(
            bundle.join("nros-board.toml"),
            STM32_TOML.replace("stm32f4\"", "deepx\""),
        )
        .unwrap();
        write_board_package_xml(&bundle, &["deepx"]);

        let cat =
            BoardCatalog::load_with_extra(&repo_root_for_tests(), &[tmp.path().to_path_buf()])
                .expect("bundle-depth descriptor loads");
        assert!(
            cat.descriptors()
                .iter()
                .any(|d| d.names.iter().any(|n| n == "deepx")),
            "a board one level below the root must be found"
        );
    }

    /// A pruned or opted-out subtree stays invisible at depth.
    ///
    /// The walk got deeper, so the prune rules stopped being decorative. They
    /// are `provider_scan`'s, reached by `pub` rather than copied.
    #[test]
    fn the_deep_walk_honours_prunes_and_ignore_markers() {
        let tmp = tempfile::tempdir().expect("tempdir");
        for (rel, marker) in [
            ("target/nros-board-buildx", None),
            ("vendored/nros-board-optedx", Some("COLCON_IGNORE")),
        ] {
            let dir = tmp.path().join(rel);
            std::fs::create_dir_all(&dir).unwrap();
            let name = dir.file_name().unwrap().to_str().unwrap().to_string();
            let board = name.trim_start_matches("nros-board-").to_string();
            std::fs::write(
                dir.join("nros-board.toml"),
                STM32_TOML.replace("stm32f4\"", &format!("{board}\"")),
            )
            .unwrap();
            // Deliberately NOT announced: if a prune ever regressed, D5 would
            // mask it as an Unannounced error instead of the missed prune it is.
            if let Some(m) = marker {
                std::fs::write(dir.parent().unwrap().join(m), "").unwrap();
            }
        }

        let cat =
            BoardCatalog::load_with_extra(&repo_root_for_tests(), &[tmp.path().to_path_buf()])
                .expect("pruned and ignored subtrees must not even be read");
        for absent in ["buildx", "optedx"] {
            assert!(
                !cat.descriptors()
                    .iter()
                    .any(|d| d.names.iter().any(|n| n == absent)),
                "{absent} sits in a pruned/ignored subtree and must not resolve"
            );
        }
    }

    #[test]
    fn an_extra_root_descriptor_joins_the_catalog_with_absolute_source() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let crate_dir = tmp.path().join("nros-board-vendorx");
        std::fs::create_dir_all(&crate_dir).unwrap();
        std::fs::write(
            crate_dir.join("nros-board.toml"),
            STM32_TOML.replace("stm32f4\"", "vendorx\""),
        )
        .unwrap();
        // RFC-0064 R5 D5 — a board is a package, out of tree exactly as in it,
        // so the fixture announces itself. Before D5 this file was absent and
        // the board resolved anyway, which is the asymmetry D5 closes.
        write_board_package_xml(&crate_dir, &["vendorx"]);

        let cat =
            BoardCatalog::load_with_extra(&repo_root_for_tests(), &[tmp.path().to_path_buf()])
                .expect("load with extra root");
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == "vendorx"))
            .expect("extra-root board resolves by name");
        let src = d.source.as_deref().expect("source recorded");
        assert!(
            std::path::Path::new(src).is_absolute(),
            "extra-root source must be absolute, got {src}"
        );
    }

    /// An empty / unset extra list is exactly the old behavior.
    #[test]
    fn an_unknown_key_names_its_near_matches_and_the_roots_searched() {
        // RFC-0135 D8: switching boards is where a misspelled key happens, so
        // the refusal leads with the likely fix and says where it looked.
        let root = repo_root_for_tests();
        let extra = crate::test_support::scratch_dir("nros-near-match-extra-root");
        let cat = BoardCatalog::load_with_extra(&root, std::slice::from_ref(&extra)).expect("load");
        let text = cat
            .unknown_board(
                "`[image.talker] board = \"mps2-an385-freertoss\"`",
                "mps2-an385-freertoss",
            )
            .to_string();
        assert!(
            text.starts_with("error[NROS-0002]: `[image.talker] board"),
            "{text}"
        );
        assert!(
            text.contains("did you mean `mps2-an385-freertos`"),
            "{text}"
        );
        assert!(
            text.contains("packages/boards"),
            "names the in-tree root: {text}"
        );
        assert!(
            text.contains(&format!(
                "{} (from $NROS_EXTRA_BOARD_PATH)",
                extra.display()
            )),
            "names the extra root: {text}"
        );
        // Nothing near: no guess, still the roots and the full listing's verb.
        let far = cat.unknown_board("board key `zzzz`", "zzzz").to_string();
        assert!(far.contains("no board key is close to `zzzz`"), "{far}");
        assert!(far.contains("nros board list"), "{far}");
    }

    #[test]
    fn no_extra_roots_is_the_plain_in_tree_catalog() {
        let root = repo_root_for_tests();
        let plain = BoardCatalog::load_with_extra(&root, &[]).expect("load");
        assert!(
            plain
                .descriptors()
                .iter()
                .all(|d| !d.source.as_deref().unwrap_or("").starts_with('/')),
            "in-tree sources stay workspace-relative"
        );
    }

    /// #6204 -- `link_kind = "cmake"` is a stated board fact: it parses, the
    /// one accessor reports it, and a value the enum does not know is refused
    /// at catalog load rather than read as some other road.
    #[test]
    fn link_kind_cmake_is_the_one_cmake_links_fact() {
        let with = |lk: &str| {
            STM32_TOML.replacen("link_kind = \"none\"", &format!("link_kind = \"{lk}\""), 1)
        };
        let d = parse_one_for_test(&with("cmake"));
        assert_eq!(d.link_kind(), LinkKind::Cmake);
        assert!(d.cmake_links_image());
        assert!(!parse_one_for_test(STM32_TOML).cmake_links_image());
        let err = BoardFile::parse(&with("tiarmlnk")).expect_err("an unknown link_kind");
        assert!(err.to_string().contains("tiarmlnk"), "{err}");
    }

    const STM32_TOML: &str = r##"
[[board]]
names = ["stm32f4", "stm32f429"]
platform = "stm32"
target = "thumbv7em-none-eabihf"
toolchain = "stable"
platform_feature = "platform-bare-metal"
local_aliases = ["platform-stm32"]
link_kind = "none"
entry_kind = "board-run"
chip = "stm32f429"
board_crate = "nros-board-stm32f4"
cargo_config = """
[build]
target = "thumbv7em-none-eabihf"
"""

[board.entry]
crate_name = "nros_board_stm32f4"
signature = "#[nros_board_stm32f4::entry]\nfn main() -> !"
crate_root_extra = "use panic_probe as _;"
crate_root_deps = ["panic-probe = \"0.3\""]

[[board]]
names = ["stm32f407"]
platform = "stm32"
target = "thumbv7em-none-eabihf"
toolchain = "stable"
platform_feature = "platform-bare-metal"
link_kind = "none"
entry_kind = "board-run"
chip = "stm32f407"
board_crate = "nros-board-stm32f4"

[board.entry]
crate_name = "nros_board_stm32f4"
signature = "#[nros_board_stm32f4::entry]\nfn main() -> !"
"##;

    fn catalog() -> BoardCatalog {
        let file: BoardFile = toml::from_str(STM32_TOML).expect("parse stm32 descriptor");
        BoardCatalog::from_descriptors(file.boards)
    }

    /// phase-241 C.4 — migration lint (merge gate): every in-tree board must
    /// declare `[board.capabilities]` rather than rely on the platform-inferred
    /// defaults. All boards declare today; this catches a future board that
    /// omits the block (which would silently inherit a possibly-wrong heap/
    /// threads default — the issue-0038 footgun).
    /// Phase 252 (issue 0072) — a board descriptor advertises the `safety-e2e`
    /// capability feature, so codegen lowers `[safety]` to that board's
    /// `safety-e2e = ["nros-rmw-zenoh?/safety-e2e"]` forwarding.
    ///
    /// phase-337 W7.a rehomed this from `stm32f4` (deleted with its board) to
    /// `bare-metal` (the mps2-an385 descriptor). The assertion is over the SET rather than one name: the
    /// point is that the forwarding chain has at least one in-tree witness, and
    /// keying it to a single board is what made a board deletion look like a
    /// capability regression.
    /// issue 0729 — a conf-bundle board (no crate, no descriptor file) must
    /// resolve as a deploy token, both by its bundle dir name and by its
    /// Zephyr board id, to its family's descriptor.
    #[test]
    fn a_bundle_board_resolves_to_its_own_descriptor() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        for token in ["fvp-aemv8r-smp", "fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp"] {
            match cat.resolve_deploy(token) {
                DeployResolution::Board(d) => {
                    assert_eq!(d.platform, PlatformKind::Zephyr);
                    // RFC-0064 R5: it lands on the FVP's OWN descriptor now.
                    // It used to land on the `zephyr` (native_sim) descriptor,
                    // because ~~`attach_bundle_aliases`~~ read the bundle's
                    // `board.cmake` and pushed both these tokens onto it as
                    // aliases -- so the FVP board had no descriptor and
                    // borrowed one, and every fact about it that the borrowed
                    // descriptor also stated was simply the wrong board's.
                    assert!(
                        d.names.iter().any(|n| n == "fvp-aemv8r-smp"),
                        "`{token}` landed on {:?}, not the FVP board",
                        d.names
                    );
                    // And the Zephyr id resolves because the descriptor DECLARES
                    // it in `[board.zephyr] west_board`, not because a name list
                    // restates it.
                    assert_eq!(
                        d.zephyr.as_ref().map(|z| z.west_board.as_str()),
                        Some("fvp_baser_aemv8r/fvp_aemv8r_aarch64/smp")
                    );
                }
                other => panic!("bundle `{token}` did not resolve: {other:?}"),
            }
        }
    }

    /// A hand-authored `names` claim always beats a bundle alias — the alias
    /// attaches only to names nothing else claims.
    #[test]
    fn bundle_aliases_never_shadow_an_authored_name() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        let claims: Vec<&BoardDescriptor> = cat
            .descriptors()
            .iter()
            .filter(|d| d.names.iter().any(|n| n == "zephyr"))
            .collect();
        assert_eq!(
            claims.len(),
            1,
            "`zephyr` must stay uniquely claimed by the authored descriptor"
        );
    }

    #[test]
    fn every_in_tree_board_declares_capabilities() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root from packages/cli/nros-cli-core")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        assert!(
            !cat.descriptors().is_empty(),
            "no boards loaded from {}/packages/boards",
            root.display()
        );
        let undeclared: Vec<String> = cat
            .descriptors()
            .iter()
            .filter(|d| !d.has_declared_capabilities())
            .map(|d| d.names.join("/"))
            .collect();
        assert!(
            undeclared.is_empty(),
            "boards relying on inferred capabilities — add [board.capabilities] \
             to their nros-board.toml: {undeclared:?}"
        );
    }

    /// Read a FreeRTOS config header and INLINE its relative `#include "..."`
    /// siblings, so the caller sees the same text the compiler does.
    ///
    /// phase-337 W5.a hoisted the shared body of `FreeRTOSConfig.h` into
    /// `nros-board-freertos/config/`, leaving each board's copy as two
    /// `#define`s plus a relative include. The agreement gate below reads that
    /// file directly, so from W5.a until phase-337 W7.b it saw NO
    /// `configSUPPORT_DYNAMIC_ALLOCATION` at all and read it as `0` — the gate
    /// went red while the thing it guards was fine. A gate that stops at the
    /// first file is narrower than the rule it enforces (the issue-0196 class),
    /// so it follows the include instead.
    ///
    /// Issue 2687 — a board header now includes the family's by NAME
    /// (`nros_freertos_family_config.h`), which the compiler finds on the
    /// family config dir after the board's own. So a quoted include is looked
    /// up beside the including file first, then in
    /// `nros_build_paths::FREERTOS_FAMILY_CONFIG_DIR` under `root`; stopping at
    /// the first read every family setting as `0` again.
    ///
    /// Deliberately NOT a C preprocessor: it resolves `#include "path"`
    /// along that search path, depth-first, and ignores
    /// `#include <system>` and any conditional compilation. That is exactly the
    /// shape these config headers use, and anything richer would be a second
    /// implementation of cpp living in a test.
    fn read_freertos_config(path: &std::path::Path, root: &std::path::Path) -> Option<String> {
        fn walk(path: &std::path::Path, family: &std::path::Path, depth: usize, out: &mut String) {
            // A cycle or a pathological chain must not hang the test suite.
            if depth > 8 {
                return;
            }
            let Ok(src) = std::fs::read_to_string(path) else {
                return;
            };
            let dir = path.parent().unwrap_or(std::path::Path::new("."));
            for line in src.lines() {
                let trimmed = line.trim();
                if let Some(rest) = trimmed.strip_prefix("#include")
                    && let Some(open) = rest.find('"')
                    && let Some(close) = rest[open + 1..].find('"')
                {
                    let rel = &rest[open + 1..open + 1 + close];
                    let found = [dir.join(rel), family.join(rel)]
                        .into_iter()
                        .find(|p| p.is_file());
                    if let Some(p) = found {
                        walk(&p, family, depth + 1, out);
                    }
                    continue;
                }
                out.push_str(line);
                out.push('\n');
            }
        }
        if !path.exists() {
            return None;
        }
        let family = root.join(nros_build_paths::FREERTOS_FAMILY_CONFIG_DIR);
        let mut out = String::new();
        walk(path, &family, 0, &mut out);
        Some(out)
    }

    /// `#define <name> <val>` is present with a non-zero `<val>` (the FreeRTOS
    /// idiom for an enabled feature). Absent or `0` → false.
    fn freertos_define_is_one(src: &str, name: &str) -> bool {
        src.lines().any(|line| {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("#define") else {
                return false;
            };
            let mut it = rest.split_whitespace();
            it.next() == Some(name) && it.next().and_then(|v| v.parse::<i64>().ok()) == Some(1)
        })
    }

    /// Phase 241.C.2b — for a FreeRTOS board that co-locates its
    /// `config/FreeRTOSConfig.h`, the declared `[board.capabilities]` must AGREE
    /// with the RTOS config it claims to mirror, not silently override it:
    /// `configSUPPORT_DYNAMIC_ALLOCATION` ↔ `heap`, `configUSE_MUTEXES` ↔
    /// `threads`. Catches the #38-class drift (board.toml says heap-capable but
    /// the FreeRTOS config disabled dynamic allocation) at merge time rather than
    /// in an e2e dispatch. (Zephyr's heap/mutex live in per-app Kconfig, not a
    /// board-local file, so they stay config-derived — see 241.C.2b note.)
    #[test]
    fn freertos_capabilities_agree_with_freertosconfig() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root from packages/cli/nros-cli-core")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        let mut checked = 0usize;
        for d in cat.descriptors() {
            if d.platform != PlatformKind::Freertos {
                continue;
            }
            let Some(rel) = d.crate_path_rel() else {
                continue;
            };
            let cfg = root.join(&rel).join("config/FreeRTOSConfig.h");
            // Follows the board's include of the family header by name; a
            // board with no co-located config at all yields `None` and is
            // skipped, exactly as before.
            let Some(src) = read_freertos_config(&cfg, &root) else {
                continue; // board without a co-located config — nothing to cross-check
            };
            let caps = d.capabilities();
            let cfg_heap = freertos_define_is_one(&src, "configSUPPORT_DYNAMIC_ALLOCATION");
            let cfg_threads = freertos_define_is_one(&src, "configUSE_MUTEXES");
            let name = d.names.join("/");
            assert_eq!(
                caps.heap,
                cfg_heap,
                "board `{name}`: [board.capabilities] heap={} but \
                 configSUPPORT_DYNAMIC_ALLOCATION={} in {}",
                caps.heap,
                cfg_heap as u8,
                cfg.display()
            );
            assert_eq!(
                caps.threads,
                cfg_threads,
                "board `{name}`: [board.capabilities] threads={} but \
                 configUSE_MUTEXES={} in {}",
                caps.threads,
                cfg_threads as u8,
                cfg.display()
            );
            checked += 1;
        }
        assert!(
            checked > 0,
            "no FreeRTOS board with a co-located config/FreeRTOSConfig.h was \
             cross-checked — the C.2b agreement guard is vacuous"
        );
    }

    #[test]
    fn resolves_board_by_alias() {
        let cat = catalog();
        let d = cat.resolve("stm32f4", "thumbv7em-none-eabihf").unwrap();
        assert_eq!(d.platform, PlatformKind::Stm32);
        assert_eq!(d.chip.as_deref(), Some("stm32f429"));
        // alias of the same descriptor
        assert_eq!(
            cat.resolve("stm32f429", "thumbv7em-none-eabihf")
                .unwrap()
                .chip
                .as_deref(),
            Some("stm32f429")
        );
    }

    #[test]
    fn multi_board_crate_distinguishes_by_name() {
        let cat = catalog();
        // Same crate, different chip.
        let f407 = cat.resolve("stm32f407", "thumbv7em-none-eabihf").unwrap();
        assert_eq!(f407.chip.as_deref(), Some("stm32f407"));
        assert_eq!(f407.board_crate.as_deref(), Some("nros-board-stm32f4"));
    }

    #[test]
    fn crate_path_defaults_under_packages_boards() {
        let cat = catalog();
        let d = cat.resolve("stm32f4", "thumbv7em-none-eabihf").unwrap();
        assert_eq!(
            d.crate_path_rel().as_deref(),
            Some("packages/boards/nros-board-stm32f4")
        );
    }

    #[test]
    fn cargo_config_substitutes_workspace() {
        let descriptor = BoardDescriptor {
            names: vec!["x".into()],
            west_board: None,
            cmake_module: None,
            platform: PlatformKind::ThreadxRiscv64,
            platform_name: None,
            target: None,
            toolchain: Toolchain::Stable,
            platform_feature: "platform-threadx".into(),
            local_aliases: vec![],
            link_kind_stated: Some(LinkKind::None),
            frameworks: Vec::new(),
            entry_types: Default::default(),
            entry_shapes: Vec::new(),
            entry_kind: EntryKind::BoardRun,
            supported_netstacks: Vec::new(),
            chip: None,
            board_crate: None,
            crate_path: None,
            board_features: vec![],
            priority_plan: None,
            rx: None,
            sched: None,
            run: None,
            console: None,
            flash: None,
            cargo_config: Some("inc = \"${workspace}/third-party/x\"".into()),
            entry: None,
            disambiguate_by_target: None,
            capabilities: None,
            memory: None,
            sdk: None,
            root: None,
            cmake: None,
            c: None,
            linux: None,
            source: None,
            zephyr: None,
            nuttx: None,
            platformio: None,
            provisioning: None,
        };
        let rendered = descriptor.cargo_config_rendered(Path::new("/ws")).unwrap();
        assert_eq!(rendered, "inc = \"/ws/third-party/x\"");
    }

    /// phase-341 W2 — `PlatformKind::kebab()` must spell each variant exactly
    /// as serde deserializes it, since the deploy→descriptor fallback compares
    /// a leaf's `deploy` token against that spelling. A hand-written match can
    /// drift from `rename_all`; this closes the loop on every variant.
    #[test]
    fn platform_kebab_round_trips() {
        use PlatformKind::*;
        for p in [
            Posix,
            Freertos,
            BareMetal,
            Nuttx,
            Zephyr,
            ThreadxLinux,
            ThreadxRiscv64,
            Stm32,
        ] {
            let back: PlatformKind = serde_json::from_str(&format!("\"{}\"", p.kebab()))
                .unwrap_or_else(|e| panic!("`{}` does not deserialize back: {e}", p.kebab()));
            assert_eq!(back, p, "kebab() spelling disagrees with serde for {p:?}");
        }
    }

    /// phase-341 W2 — the ambiguity the phase doc names: two NuttX descriptors
    /// share `platform = "nuttx"` (and back the same crate), and are told apart
    /// only by `names`. Resolution must pick the arm board for `deploy =
    /// "nuttx"` and the riscv one for `deploy = "nuttx-riscv"` — a projection
    /// that swapped them would write the wrong triple and link args.
    #[test]
    fn deploy_resolves_the_two_nuttx_boards_apart() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        let arm = match cat.resolve_deploy("nuttx") {
            DeployResolution::Board(d) => d,
            other => panic!("deploy `nuttx` did not resolve: {other:?}"),
        };
        let riscv = match cat.resolve_deploy("nuttx-riscv") {
            DeployResolution::Board(d) => d,
            other => panic!("deploy `nuttx-riscv` did not resolve: {other:?}"),
        };
        let arm_cfg = arm.cargo_config.as_deref().expect("arm board cargo_config");
        let riscv_cfg = riscv
            .cargo_config
            .as_deref()
            .expect("riscv board cargo_config");
        assert!(
            arm_cfg.contains("armv7a-nuttx-eabihf"),
            "`nuttx` resolved to a board whose cargo_config is not the arm one:\n{arm_cfg}"
        );
        assert!(
            riscv_cfg.contains("riscv"),
            "`nuttx-riscv` resolved to a board whose cargo_config is not the riscv one:\n{riscv_cfg}"
        );
        // Both descriptors are read from the same file; the header a projection
        // writes must still name it.
        assert_eq!(
            arm.source.as_deref(),
            Some("packages/boards/nros-board-nuttx-qemu/nros-board.toml")
        );
    }

    /// phase-500 W5 — `posix` is the PLATFORM, and the platform rule once
    /// answered it with the host board; `native` is retired (W1). Both are
    /// `Unknown`, while the host board's one name and every other platform
    /// token still resolve, so the guard is not "drop the platform rule".
    #[test]
    fn retired_host_board_keys_resolve_to_nothing() {
        // The REAL catalog: only it has the posix-platform host board that the
        // platform rule would answer `posix` with.
        let cat = BoardCatalog::load(&repo_root_for_tests()).expect("load catalog");
        for key in ["posix", "native"] {
            assert!(
                matches!(cat.resolve_deploy(key), DeployResolution::Unknown),
                "`{key}` must not resolve to a board"
            );
        }
        match cat.resolve_deploy("linux") {
            DeployResolution::Board(d) => assert_eq!(d.platform, PlatformKind::Posix),
            other => panic!("`linux` must resolve to the host board, got {other:?}"),
        }
    }

    /// A token no descriptor claims resolves to `Unknown` — never to "the first
    /// board that looked close". The caller writes nothing for these.
    #[test]
    fn unclaimed_deploy_token_is_unknown() {
        let cat = catalog();
        assert!(matches!(
            cat.resolve_deploy("some-out-of-tree-board"),
            DeployResolution::Unknown
        ));
    }

    /// Two descriptors sharing a `names` entry (`threadx` → riscv64 vs linux)
    /// are AMBIGUOUS without a target to test `target_contains` against. Real
    /// catalog: the pair exists in tree, and no leaf may silently get one.
    #[test]
    fn deploy_shared_by_two_boards_is_ambiguous() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let cat = BoardCatalog::load(&root).expect("load real board catalog");
        match cat.resolve_deploy("threadx") {
            DeployResolution::Ambiguous(names) => {
                assert!(
                    names.len() >= 2,
                    "expected several candidates, got {names:?}"
                );
            }
            other => panic!("`threadx` is claimed by two boards, got {other:?}"),
        }
    }

    /// The `platform` fallback — the mapping
    /// the retired `check-board-cargo-config-applied` gate used — resolves a token no board
    /// NAMES, and only when a single board declares that platform.
    #[test]
    fn deploy_falls_back_to_platform_when_unique() {
        let cat = catalog();
        // `stm32` is declared by both stm32 descriptors → ambiguous, not a guess.
        assert!(matches!(
            cat.resolve_deploy("stm32"),
            DeployResolution::Ambiguous(_)
        ));
        let mut boards = catalog().descriptors;
        boards.retain(|d| d.names.iter().any(|n| n == "stm32f407"));
        let cat = BoardCatalog::from_descriptors(boards);
        match cat.resolve_deploy("stm32") {
            DeployResolution::Board(d) => assert_eq!(d.chip.as_deref(), Some("stm32f407")),
            other => panic!("unique platform must resolve, got {other:?}"),
        }
    }

    /// Issue 0951 — every shipped board's triple comes out of its
    /// `cargo_config` template, because no descriptor sets the `target` field
    /// on `[[board]]`. Before this, `BoardDescriptor::target` was `None` for
    /// EVERY board in the tree and both readers silently got nothing.
    #[test]
    fn a_target_spec_path_names_its_file_stem() {
        assert_eq!(
            triple_of_build_target("thumbv7m-none-eabi"),
            "thumbv7m-none-eabi"
        );
        assert_eq!(
            triple_of_build_target(
                "${workspace}/packages/boards/b/riscv32imac-unknown-nuttx-elf.json"
            ),
            "riscv32imac-unknown-nuttx-elf"
        );
        assert_eq!(triple_of_build_target("local-spec.json"), "local-spec");
        let cfg = "[build]\ntarget = \"${workspace}/x/riscv32imac-unknown-nuttx-elf.json\"\n\
                   [target.riscv32imac-unknown-nuttx-elf]\nlinker = \"riscv-none-elf-gcc\"\n";
        assert_eq!(
            target_from_cargo_config(cfg).as_deref(),
            Some("riscv32imac-unknown-nuttx-elf")
        );
    }

    #[test]
    fn shipped_boards_resolve_their_rustc_triple() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&repo).expect("in-tree catalog");
        for (board, want) in [
            ("mps2-an385-freertos", "thumbv7m-none-eabi"),
            ("mps3-an536-freertos", "armv8r-none-eabihf"),
            // States `[build] target` as a PATH to its own target spec
            // (phase-445); the triple is the spec's file stem.
            ("nuttx-riscv", "riscv32imac-unknown-nuttx-elf"),
        ] {
            let d = match catalog.resolve_deploy(board) {
                DeployResolution::Board(d) => d,
                other => panic!("{board} does not resolve: {other:?}"),
            };
            assert_eq!(
                d.target.as_deref(),
                Some(want),
                "{board} must state its triple"
            );
        }
        // A host board has no cross triple, and inventing one would be worse
        // than `None` — the caller's default IS the host.
        let host = match catalog.resolve_deploy("threadx-linux") {
            DeployResolution::Board(d) => d,
            other => panic!("threadx-linux does not resolve: {other:?}"),
        };
        assert_eq!(host.target, None);
    }

    /// `[build].target` wins, and several `[target.*]` tables are ambiguous
    /// rather than first-wins — collapsing them is how one board answers for
    /// another.
    #[test]
    fn a_triple_is_inferred_only_when_unambiguous() {
        assert_eq!(
            target_from_cargo_config("[target.thumbv7m-none-eabi]\nrunner = \"q\"\n").as_deref(),
            Some("thumbv7m-none-eabi")
        );
        assert_eq!(
            target_from_cargo_config(
                "[build]\ntarget = \"riscv32imc-unknown-none-elf\"\n\
                 [target.riscv32imc-unknown-none-elf]\nrunner = \"q\"\n"
            )
            .as_deref(),
            Some("riscv32imc-unknown-none-elf")
        );
        assert_eq!(
            target_from_cargo_config(
                "[target.thumbv7m-none-eabi]\nrunner = \"a\"\n\
                 [target.armv8r-none-eabihf]\nrunner = \"b\"\n"
            ),
            None,
            "two triples, no `[build]` — ambiguous"
        );
        // A triple MENTIONED in a rustflag is not a declaration. This is why
        // the template is parsed as TOML rather than matched with a regex.
        assert_eq!(
            target_from_cargo_config(
                "[build]\nrustflags = [\"--sysroot=/x/thumbv7m-none-eabi\"]\n"
            ),
            None
        );
        assert_eq!(target_from_cargo_config("not = valid toml ["), None);
    }

    #[test]
    fn unknown_board_on_linux_target_falls_back_to_posix() {
        let mut boards = catalog().descriptors;
        boards.push(BoardDescriptor {
            names: vec!["native".into(), "posix".into()],
            west_board: None,
            cmake_module: None,
            platform: PlatformKind::Posix,
            platform_name: None,
            target: None,
            toolchain: Toolchain::Stable,
            platform_feature: "platform-posix".into(),
            local_aliases: vec![],
            link_kind_stated: Some(LinkKind::None),
            frameworks: Vec::new(),
            entry_types: Default::default(),
            entry_shapes: Vec::new(),
            entry_kind: EntryKind::HostedMain,
            supported_netstacks: Vec::new(),
            chip: None,
            board_crate: None,
            crate_path: None,
            board_features: vec![],
            priority_plan: None,
            rx: None,
            sched: None,
            run: None,
            console: None,
            flash: None,
            cargo_config: None,
            entry: None,
            disambiguate_by_target: None,
            capabilities: None,
            memory: None,
            sdk: None,
            root: None,
            cmake: None,
            c: None,
            linux: None,
            source: None,
            zephyr: None,
            nuttx: None,
            platformio: None,
            provisioning: None,
        });
        let cat = BoardCatalog::from_descriptors(boards);
        let d = cat
            .resolve("some-unknown", "x86_64-unknown-linux-gnu")
            .unwrap();
        assert_eq!(d.platform, PlatformKind::Posix);
    }

    /// Every crate a `crate_root_extra` `use`s must be a declared dependency.
    ///
    /// phase-383 W9.b. While entries were hand-written a human wrote both the
    /// `use` and the `[dependencies]` line, so they could not drift; a
    /// GENERATED entry gets only what the descriptor declares, and
    /// `nros build freertos` emitted `use panic_semihosting as _;` into a
    /// manifest with no `panic-semihosting`. The failure was a compile error in
    /// a generated tree — far from the descriptor that caused it.
    ///
    /// Checks the SHIPPED catalog, and skips `use`s of the board's own crate
    /// (the emitter always depends on that one).
    #[test]
    fn every_crate_root_use_has_a_declared_dependency() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf();
        let catalog = BoardCatalog::load(&root)
            .unwrap_or_else(|e| panic!("shipped board catalog under {}: {e}", root.display()));
        let mut checked = 0;
        for d in catalog.descriptors() {
            let Some(entry) = d.entry.as_ref() else {
                continue;
            };
            for (extra, deps) in [
                (&entry.crate_root_extra, &entry.crate_root_deps),
                (&entry.own_panic_root_extra, &entry.own_panic_root_deps),
            ] {
                for line in extra.lines() {
                    let line = line.trim();
                    let Some(rest) = line.strip_prefix("use ") else {
                        continue;
                    };
                    let krate = rest
                        .split([' ', ';', ':'])
                        .next()
                        .unwrap_or_default()
                        .trim();
                    if krate.is_empty() || krate == entry.crate_name {
                        continue;
                    }
                    let dashed = krate.replace('_', "-");
                    let declared = deps.iter().any(|dep| {
                        dep.split(['=', ' ']).next().unwrap_or_default().trim() == dashed
                    });
                    assert!(
                        declared,
                        "board {:?}: `crate_root_extra` uses `{krate}` but \
                     `crate_root_deps` does not declare `{dashed}`. A generated \
                     entry would emit the `use` with no dependency and fail to \
                     compile (phase-383 W9.b).",
                        d.names
                    );
                    checked += 1;
                }
            }
        }
        assert!(
            checked > 0,
            "no crate-root `use` was checked — the descriptors moved and this \
             gate is now inert"
        );
    }
}

#[cfg(test)]
mod workspace_board_package_tests {
    use super::*;

    fn repo_root_for_tests() -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root")
            .to_path_buf()
    }

    /// A board declared BY the workspace, as one of its packages.
    ///
    /// Before this, a user's board had to live outside their workspace and be
    /// reached through `$NROS_EXTRA_BOARD_PATH` — ambient state, set per shell,
    /// invisible in the command that ran. Everything else a workspace needs is
    /// declared inside it; a board is not special.
    #[test]
    fn a_package_carrying_a_descriptor_joins_the_catalog() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("src").join("my_board");
        std::fs::create_dir_all(&pkg).unwrap();
        std::fs::write(
            pkg.join("nros-board.toml"),
            r#"
[[board]]
names = ["my-board"]
west_board = "qemu_cortex_m3"
platform = "zephyr"
toolchain = "stable"
platform_feature = "platform-zephyr"
link_kind = "none"
entry_kind = "zephyr-staticlib"
"#,
        )
        .unwrap();

        let cat =
            BoardCatalog::load_with_packages(&repo_root_for_tests(), std::slice::from_ref(&pkg))
                .expect("load");
        let d = cat
            .resolve("my-board", "")
            .expect("the workspace's own board");
        assert_eq!(d.platform, PlatformKind::Zephyr);
        // The name west is given, which is NOT the name the workspace uses.
        assert_eq!(d.west_board.as_deref(), Some("qemu_cortex_m3"));
    }

    /// A package with no descriptor is simply not a board — the common case,
    /// and it must cost nothing and raise nothing.
    #[test]
    fn a_package_without_a_descriptor_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg = tmp.path().join("src").join("talker_pkg");
        std::fs::create_dir_all(&pkg).unwrap();

        let with =
            BoardCatalog::load_with_packages(&repo_root_for_tests(), std::slice::from_ref(&pkg))
                .expect("load");
        let without = BoardCatalog::load_with_extra(&repo_root_for_tests(), &[]).expect("load");
        assert_eq!(with.descriptors.len(), without.descriptors.len());
    }

    /// `west_board` is optional, and its absence means "the authored name is
    /// already the one west knows" — which is what every in-tree descriptor
    /// relies on, so a missing field must not change them.
    #[test]
    fn west_board_is_absent_on_the_in_tree_descriptors() {
        let cat = BoardCatalog::load_with_extra(&repo_root_for_tests(), &[]).expect("load");
        let zephyr = cat
            .resolve("native_sim/native/64", "")
            .expect("the zephyr board");
        assert_eq!(zephyr.west_board, None);
    }

    /// Issue 2179 -- a board package answers for its OWN Zephyr board in any
    /// spelling, and for no other: the generic `zephyr` package (native_sim)
    /// must not describe an mps2/an385 build, nor the mps2 package a
    /// native_sim one.
    #[test]
    fn a_board_package_builds_only_its_own_west_board() {
        let cat = BoardCatalog::load_with_extra(&repo_root_for_tests(), &[]).expect("load");
        let generic = crate::cmd::board_facts::resolve_board(&cat, "zephyr").expect("zephyr");
        for w in [
            "native_sim/native/64",
            "native_sim",
            "native_sim/native",
            "native_sim_64",
            "",
        ] {
            assert!(generic.builds_west_board(w), "{w}");
        }
        for w in ["mps2/an385", "mps2_an385", "qemu_cortex_a53", "native"] {
            assert!(!generic.builds_west_board(w), "{w}");
        }
        let mps2 = crate::cmd::board_facts::resolve_board(&cat, "mps2-an385-zephyr")
            .expect("mps2-an385-zephyr");
        assert!(mps2.builds_west_board("mps2/an385"));
        assert!(mps2.builds_west_board("mps2_an385"));
        assert!(!mps2.builds_west_board("native_sim/native/64"));
        assert!(!mps2.builds_west_board("mps2/an521"));
        assert!(!mps2.builds_west_board("mps2_an521"));
    }

    /// `deny_unknown_fields` is only worth having if it is exercised against
    /// the REAL descriptors, not a fixture. Six of them declare
    /// `[board.priority_plan]`, which no field modelled until this change — so
    /// a naive `deny_unknown_fields` would have rejected them and this test is
    /// what says so.
    #[test]
    fn every_in_tree_descriptor_parses_under_deny_unknown_fields() {
        let root = repo_root_for_tests();
        let cat = BoardCatalog::load_with_extra(&root, &[]).expect(
            "every packages/boards/*/nros-board.toml must parse; an unknown-field              error here names the key and the file",
        );
        assert!(
            cat.descriptors.len() >= 12,
            "expected the in-tree board descriptors, found {}",
            cat.descriptors.len()
        );
        assert!(
            cat.descriptors.iter().any(|d| d.priority_plan.is_some()),
            "at least one in-tree board declares [board.priority_plan]; if none              does, this test has stopped covering the case it exists for"
        );
    }

    /// phase-528 W2 — `[board.run]` / `[board.console]` load, render the QEMU
    /// line in its one order, and refuse the shapes serde cannot express.
    #[test]
    fn board_run_and_console_load_render_and_refuse() {
        const HEAD: &str = "[[board]]\nnames = [\"demo\"]\nplatform = \"bare-metal\"\n\
                            toolchain = \"stable\"\nentry_kind = \"board-run\"\n";
        let f = BoardFile::parse(&format!(
            "{HEAD}[board.run]\nemulator = \"qemu:mps2-an385\"\n\
             [board.run.qemu]\nsystem = \"arm\"\ncpu = \"cortex-m3\"\nicount = \"shift=auto\"\n\
             semihosting = true\nnic_model = \"lan9118\"\n\
             [board.console]\nkind = \"semihosting\"\n"
        ))
        .expect("loads");
        let d = &f.boards[0];
        assert_eq!(
            d.cargo_runner().as_deref(),
            Some(
                "qemu-system-arm -cpu cortex-m3 -machine mps2-an385 -display none -icount shift=auto \
                 -semihosting-config enable=on,target=native -nic user,model=lan9118 -kernel"
            )
        );
        assert_eq!(
            d.console.as_ref().and_then(|c| c.kind),
            Some(ConsoleKind::Semihosting)
        );

        // `machine` overrides the emulator's machine word; no cpu, no NIC.
        let f = BoardFile::parse(&format!(
            "{HEAD}[board.run]\nemulator = \"qemu:x\"\n[board.run.qemu]\nsystem = \"arm\"\n\
             machine = \"mps3-an536\"\nsemihosting = true\n"
        ))
        .unwrap();
        assert_eq!(
            f.boards[0].cargo_runner().as_deref(),
            Some(
                "qemu-system-arm -machine mps3-an536 -display none \
                 -semihosting-config enable=on,target=native -kernel"
            )
        );

        for (body, needle) in [
            (
                "[board.run]\nhost = true\nemulator = \"qemu:x\"\n",
                "OR under an emulator",
            ),
            ("[board.run]\nemulator = \"qemu\"\n", "<kind>:<machine>"),
            ("[board.run]\nemulator = \"bochs:x\"\n", "<kind>:<machine>"),
            (
                "[board.run]\nemulator = \"fvp:M\"\n[board.run.qemu]\nsystem = \"arm\"\n",
                "needs `[board.run] emulator = \"qemu:",
            ),
            ("[board.run]\nemulatr = \"qemu:x\"\n", "unknown field"),
            (
                "[board.run]\nemulator = \"qemu:x\"\n[board.run.qemu]\nsystem = \"arm\"\nkvm = true\n",
                "unknown field",
            ),
            (
                "[board.console]\nkind = \"stdio\"\nbaud = 115200\n",
                "serial console",
            ),
            ("[board.console]\nkind = \"jtag\"\n", "unknown variant"),
            (
                "[board.run]\nemulator = \"qemu:x\"\n[board.run.renode]\nlink = \"usart3\"\n",
                "needs `[board.run] emulator = \"renode:",
            ),
            // RFC-0115 Amendment 1: a paid hosted simulator is no emulator
            // kind, so Wokwi is refused like any unknown one, and its wiring
            // table is no field.
            ("[board.run]\nemulator = \"wokwi:x\"\n", "<kind>:<machine>"),
            (
                "[board.run]\nemulator = \"renode:x\"\n[board.run.wokwi]\nlink = [\"GP0\", \"GP1\"]\n",
                "unknown field",
            ),
            (
                "[board.run]\nemulator = \"renode:x\"\n[board.run.renode]\nlink = \"u\"\nuart = \"v\"\n",
                "unknown field",
            ),
        ] {
            let err = BoardFile::parse(&format!("{HEAD}{body}"))
                .expect_err(body)
                .to_string();
            assert!(err.contains(needle), "{body:?}: {err}");
        }
    }

    /// phase-529 W1 — `[board.flash]` loads typed, a board may state it beside
    /// `[board.run]` (a twin is a second target), and a board table must name
    /// how it flashes; a console here must state its kind.
    #[test]
    fn board_flash_loads_beside_board_run_and_refuses_what_it_cannot_run() {
        const HEAD: &str = "[[board]]\nnames = [\"demo\"]\nplatform = \"zephyr\"\n\
                            toolchain = \"stable\"\nentry_kind = \"zephyr-staticlib\"\n";
        let f = BoardFile::parse(&format!(
            "{HEAD}[board.run]\nemulator = \"renode:x\"\n\
             [board.flash]\nmethod = \"probe-rs\"\nchip = \"STM32F767ZITx\"\n\
             prepare = [{{ say = \"Press RESET\", wait_for = \"usb:0483:374b\" }}]\n\
             [board.console]\nkind = \"serial\"\nusb = \"0483:374b\"\nbaud = 115200\n"
        ))
        .expect("loads");
        let d = &f.boards[0];
        let flash = d.flash.as_ref().unwrap();
        assert_eq!(flash.method.as_deref(), Some("probe-rs"));
        assert!(matches!(
            flash.prepare[0],
            PrepareStep::SayThenWait {
                wait_for: WaitFor::Usb(UsbId {
                    vid: 0x0483,
                    pid: 0x374b
                }),
                ..
            }
        ));
        assert!(d.run.is_some(), "a twin and a flasher on one board");
        for (body, needle) in [
            ("[board.flash]\nchip = \"x\"\n", "neither `method`"),
            (
                "[board.flash]\nmethod = \"west\"\ncommand = \"x {hex}\"\n",
                "alternatives",
            ),
            (
                "[board.flash]\ncommand = \"pyocd {image}\"\n",
                "unknown placeholder",
            ),
            (
                "[board.flash]\nmethod = \"west\"\nport = \"/dev/ttyACM0\"\n",
                "unknown field",
            ),
            ("[board.console]\nbaud = 115200\n", "no `kind`"),
        ] {
            let err = BoardFile::parse(&format!("{HEAD}{body}"))
                .expect_err(body)
                .to_string();
            assert!(err.contains(needle), "{body:?}: {err}");
        }
    }

    /// phase-528 W2 — a launch string in either retired place is refused
    /// naming `[board.run]`, never parsed or ignored.
    #[test]
    fn a_retired_runner_string_is_refused_naming_board_run() {
        const HEAD: &str = "[[board]]\nnames = [\"demo\"]\nplatform = \"zephyr\"\n\
                            toolchain = \"stable\"\nentry_kind = \"zephyr-staticlib\"\n";
        for body in [
            "cargo_config = \"\"\"\n[target.thumbv7m-none-eabi]\nrunner = \"qemu-system-arm -kernel\"\n\"\"\"\n",
            "[board.zephyr]\nwest_board = \"b/s\"\nrunner = \"armfvp\"\n",
        ] {
            let err = BoardFile::parse(&format!("{HEAD}{body}"))
                .expect_err(body)
                .to_string();
            assert!(
                err.contains("is retired") && err.contains("[board.run]") && err.contains("demo"),
                "{body:?}: {err}"
            );
        }
    }

    /// phase-528 W2 acceptance — no in-tree descriptor carries a launch
    /// string, and the QEMU boards' rendered lines are the ones their
    /// `cargo_config` used to spell (byte for byte).
    #[test]
    fn in_tree_qemu_boards_render_the_lines_they_used_to_type() {
        let cat = BoardCatalog::load_with_extra(&repo_root_for_tests(), &[]).unwrap();
        let line = |name: &str| {
            cat.descriptors()
                .iter()
                .find(|d| d.names.iter().any(|n| n == name))
                .and_then(BoardDescriptor::cargo_runner)
                .unwrap_or_else(|| panic!("{name}: no [board.run.qemu]"))
        };
        let mps2 = "qemu-system-arm -cpu cortex-m3 -machine mps2-an385 -display none -icount \
                    shift=auto -semihosting-config enable=on,target=native -nic \
                    user,model=lan9118 -kernel";
        assert_eq!(line("mps2-an385-baremetal"), mps2);
        assert_eq!(line("mps2-an385-freertos"), mps2);
        assert_eq!(
            line("mps3-an536-freertos"),
            "qemu-system-arm -machine mps3-an536 -display none -icount shift=auto \
             -semihosting-config enable=on,target=native -nic user,model=lan9118 -kernel"
        );
        let fvp = cat
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == "fvp-aemv8r-smp"))
            .unwrap();
        assert_eq!(
            fvp.run.as_ref().and_then(BoardRun::zephyr_emulator),
            Some("armfvp")
        );
    }

    /// phase-544 W1: the test harness reads a board's `[board.run]` with
    /// `nros_orchestration_ir::target_exec::board_run_named`, not through this
    /// catalog. Both deserialize the same `BoardRun`; this holds the two
    /// readings equal for every name of every in-tree descriptor, so the
    /// harness's boot is the one `nros run` plans.
    #[test]
    fn board_run_reader_agrees_with_the_catalog() {
        let root = repo_root_for_tests();
        let cat = BoardCatalog::load_with_extra(&root, &[]).unwrap();
        let mut qemu_tables = 0;
        for d in cat.descriptors() {
            let src = root.join(
                d.source
                    .as_deref()
                    .expect("a loaded descriptor names its file"),
            );
            let text = std::fs::read_to_string(&src).unwrap();
            for name in &d.names {
                let run = nros_orchestration_ir::target_exec::board_run_named(&text, name)
                    .unwrap_or_else(|e| panic!("{}: {name}: {e}", src.display()));
                assert_eq!(run, d.run, "{}: {name}", src.display());
            }
            qemu_tables += usize::from(d.run.as_ref().is_some_and(|r| r.qemu.is_some()));
        }
        assert!(
            qemu_tables >= 3,
            "only {qemu_tables} `[board.run.qemu]` tables found"
        );
    }

    /// RFC-0103 D6 — the top-level `[knobs]` is the board rung and loads; a
    /// knob typo under it fails naming the key; the retired `[board.knobs]` is
    /// refused naming `[knobs]` and the board (phase-484 W8), alone or beside a
    /// `[knobs]`; and any OTHER unknown key is still refused.
    #[test]
    fn board_knobs_canonical_retired_and_typos() {
        const HEAD: &str = "[[board]]\nnames = [\"demo\"]\nplatform = \"posix\"\n\
                            toolchain = \"stable\"\nentry_kind = \"hosted-main\"\n";
        let ok = BoardFile::parse(&format!("{HEAD}\n[knobs.net]\nmax_udp_sockets = 2\n"))
            .expect("top-level [knobs] must load");
        assert_eq!(ok.boards.len(), 1);

        let typo = BoardFile::parse(&format!("{HEAD}\n[knobs.net]\nmax_udp_sokets = 2\n"))
            .expect_err("a knob typo must not load");
        assert!(typo.to_string().contains("max_udp_sokets"), "{typo}");

        for text in [
            format!("{HEAD}\n[board.knobs.net]\nmax_udp_sockets = 2\n"),
            format!(
                "[knobs.net]\nmax_udp_sockets = 1\n\n{HEAD}\n[board.knobs.net]\nmax_udp_sockets = 2\n"
            ),
        ] {
            let err = BoardFile::parse(&text).expect_err("the retired [board.knobs] must refuse");
            let msg = err.to_string();
            assert!(msg.contains("board demo"), "{msg}");
            assert!(
                msg.contains("`[board.knobs]` is a retired spelling"),
                "{msg}"
            );
            assert!(msg.contains("top-level `[knobs]`"), "{msg}");
        }

        // Any OTHER unknown key still fails, on the stripping path too.
        let other = BoardFile::parse(&format!(
            "{HEAD}supported_netstakcs = []\n\n[board.net]\nip = \"192.0.3.10\"\n"
        ))
        .expect_err("a sibling typo must still fail");
        assert!(other.to_string().contains("supported_netstakcs"), "{other}");
        let top = BoardFile::parse(&format!("[knbos.net]\nmax_udp_sockets = 2\n\n{HEAD}"))
            .expect_err("an unknown top-level table is refused");
        assert!(top.to_string().contains("knbos"), "{top}");
    }

    /// phase-418 (closed, not supported) — `orin-spe` is no platform kind: the SPE is a
    /// board over FreeRTOS. A descriptor naming it is refused with the
    /// platform it should state, instead of being built as bare-metal (what
    /// the retired ~~`OrinSpe`~~ kind did).
    #[test]
    fn orin_spe_platform_is_refused_naming_freertos() {
        let err = BoardFile::parse(
            "[[board]]\nnames = [\"orin-spe\"]\nplatform = \"orin-spe\"\n\
             toolchain = \"stable\"\nentry_kind = \"hosted-main\"\n",
        )
        .expect_err("platform = \"orin-spe\" must not load");
        let msg = err.to_string();
        assert!(msg.contains("platform = \"freertos\""), "{msg}");
        assert!(msg.contains("does not support the Orin SPE"), "{msg}");
    }

    /// phase-462 W6c -- `[board.rx]` is the board's per-frame receive cost:
    /// absent is `None` (c = 0), the floor is optional, and a misspelt key is
    /// refused naming itself rather than read as "no cost".
    #[test]
    fn board_rx_states_the_frame_cost_and_refuses_a_typo() {
        const HEAD: &str = "[[board]]\nnames = [\"demo\"]\nplatform = \"posix\"\n\
                            toolchain = \"stable\"\nentry_kind = \"hosted-main\"\n";
        let none = BoardFile::parse(HEAD).expect("a board with no [board.rx] loads");
        assert_eq!(none.boards[0].rx, None);
        let rx = BoardFile::parse(&format!("{HEAD}\n[board.rx]\nframe_cost_us = 940\n"))
            .expect("[board.rx] loads");
        assert_eq!(
            rx.boards[0].rx,
            Some(crate::entity_inventory::RxFrameCost {
                frame_cost_us: 940,
                floor_us: None,
            })
        );
        let floor = BoardFile::parse(&format!(
            "{HEAD}\n[board.rx]\nframe_cost_us = 940\nfloor_us = 11000\n"
        ))
        .expect("[board.rx] with a floor loads");
        assert_eq!(floor.boards[0].rx.and_then(|r| r.floor_us), Some(11_000));
        let typo = BoardFile::parse(&format!("{HEAD}\n[board.rx]\nframe_cost = 940\n"))
            .expect_err("a misspelt [board.rx] key is refused");
        assert!(typo.to_string().contains("frame_cost"), "{typo}");
        // The in-tree board RFC-0074 measured states its measurement.
        let cat = BoardCatalog::load_with_extra(&repo_root_for_tests(), &[]).expect("catalog");
        let mps2 = cat
            .descriptors()
            .iter()
            .find(|d| d.names.iter().any(|n| n == "mps2-an385-freertos"))
            .expect("the mps2-an385 FreeRTOS board is in the tree");
        assert_eq!(
            mps2.rx,
            Some(crate::entity_inventory::RxFrameCost {
                frame_cost_us: 940,
                floor_us: Some(11_000),
            })
        );
    }

    /// The other half of the same claim: a key nobody reads must now FAIL, and
    /// fail naming itself. Before this change it parsed and vanished.
    #[test]
    fn an_unknown_board_key_is_rejected_and_names_itself() {
        let err = toml::from_str::<BoardFile>(
            "[[board]]\n\
             names = [\"demo\"]\n\
             platform = \"posix\"\n\
             toolchain = \"stable\"\n\
             platform_feature = \"platform-posix\"\n\
             link_kind = \"none\"\n\
             entry_kind = \"hosted-main\"\n\
             supported_netstakcs = []\n",
        )
        .expect_err("a misspelled key must not parse");
        let msg = err.to_string();
        assert!(
            msg.contains("supported_netstakcs"),
            "the error must name the offending key, got: {msg}"
        );
    }
}

/// Issue 2310 — a board naming an out-of-tree platform resolves through that
/// platform's `inherits` chain to a built-in family, or is refused with the
/// line that fixes it (user ruling 2026-11-12, option 3).
#[cfg(test)]
mod platform_family_tests {
    use super::*;

    fn chain<'a>(
        rows: &'a [(&'a str, Option<&'a str>)],
    ) -> impl Fn(&str) -> Option<Option<String>> + 'a {
        move |n| {
            rows.iter()
                .find(|(name, _)| *name == n)
                .map(|(_, inh)| inh.map(str::to_string))
        }
    }

    #[test]
    fn a_built_in_name_is_its_own_family() {
        let none = chain(&[]);
        assert_eq!(
            PlatformKind::resolve_family("freertos", &none),
            Ok(PlatformKind::Freertos)
        );
    }

    #[test]
    fn an_out_of_tree_platform_takes_the_family_its_chain_reaches() {
        let rows = [
            ("acmeos", Some("acme-base")),
            ("acme-base", Some("threadx-linux")),
        ];
        assert_eq!(
            PlatformKind::resolve_family("acmeos", &chain(&rows)),
            Ok(PlatformKind::ThreadxLinux),
        );
    }

    #[test]
    fn a_chain_that_reaches_no_built_in_is_refused_naming_the_fix() {
        let rows = [("acmeos", Some("acme-base")), ("acme-base", None)];
        let err = PlatformKind::resolve_family("acmeos", &chain(&rows)).unwrap_err();
        assert!(err.contains("acmeos -> acme-base"), "{err}");
        assert!(err.contains("inherits = \"<family>\""), "{err}");
        assert!(err.contains("of `acme-base`"), "{err}");
        assert!(err.contains("bare-metal"), "{err}");
    }

    #[test]
    fn an_unanswered_name_and_a_loop_are_refused() {
        let err = PlatformKind::resolve_family("acmeos", &chain(&[])).unwrap_err();
        assert!(err.contains("--inherits <family>"), "{err}");
        let rows = [("a", Some("b")), ("b", Some("a"))];
        let err = PlatformKind::resolve_family("a", &chain(&rows)).unwrap_err();
        assert!(err.contains("loops (a -> b -> a)"), "{err}");
        let rows = [("a", Some("ghost"))];
        let err = PlatformKind::resolve_family("a", &chain(&rows)).unwrap_err();
        assert!(err.contains("names `ghost`"), "{err}");
    }

    /// A porter's platform package and board side by side under one extra
    /// root, the layout `nros new platform` + `nros new board` write.
    fn porter_root(inherits: Option<&str>) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        let plat = tmp.path().join("nros-platform-acmeos");
        std::fs::create_dir_all(&plat).unwrap();
        let line = inherits
            .map(|f| format!("inherits = \"{f}\"\n"))
            .unwrap_or_default();
        std::fs::write(
            plat.join("nros-platform.toml"),
            format!("names = [\"acmeos\"]\n{line}"),
        )
        .unwrap();
        let board = tmp.path().join("nros-board-acme");
        std::fs::create_dir_all(&board).unwrap();
        std::fs::write(
            board.join("nros-board.toml"),
            "[[board]]\nnames = [\"acme\"]\nplatform = \"acmeos\"\n\
             target = \"thumbv7m-none-eabi\"\ntoolchain = \"stable\"\n\
             entry_kind = \"board-run\"\nsupported_netstacks = []\n",
        )
        .unwrap();
        std::fs::write(
            board.join("package.xml"),
            "<package><export><nano_ros_provides kind=\"board\" name=\"acme\"/></export></package>\n",
        )
        .unwrap();
        tmp
    }

    fn empty_sdk() -> tempfile::TempDir {
        let sdk = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(sdk.path().join("packages/boards")).unwrap();
        sdk
    }

    #[test]
    fn the_catalog_resolves_a_board_on_an_out_of_tree_platform() {
        let root = porter_root(Some("bare-metal"));
        let sdk = empty_sdk();
        let cat = BoardCatalog::load_with_extra(sdk.path(), &[root.path().to_path_buf()])
            .expect("a board on an inheriting out-of-tree platform loads");
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.answers_to("acme"))
            .expect("acme resolves");
        assert_eq!(d.platform, PlatformKind::BareMetal);
        assert_eq!(d.platform_name.as_deref(), Some("acmeos"));
        assert_eq!(d.platform_feature, "platform-bare-metal");
    }

    #[test]
    fn the_catalog_refuses_a_board_on_a_platform_that_inherits_nothing() {
        let root = porter_root(None);
        let sdk = empty_sdk();
        let err = BoardCatalog::load_with_extra(sdk.path(), &[root.path().to_path_buf()])
            .unwrap_err()
            .to_string();
        assert!(err.contains("board acme"), "{err}");
        assert!(err.contains("inherits = \"<family>\""), "{err}");
    }

    #[test]
    fn platform_name_is_derived_never_stated() {
        let fam = PlatformFamilies::new(Vec::new());
        let err = BoardFile::parse_resolving(
            "[[board]]\nnames = [\"x\"]\nplatform = \"posix\"\nplatform_name = \"posix\"\n\
             toolchain = \"stable\"\n",
            &fam,
        )
        .unwrap_err()
        .to_string();
        assert!(err.contains("`platform_name` is derived"), "{err}");
    }

    /// RFC-0135 D2 -- `${board_dir}` in a board package's `cargo_config` is
    /// that package's directory, resolved when the catalog reads it, so an
    /// outside board can name its own config dir; `${workspace}` is untouched.
    #[test]
    fn board_dir_in_cargo_config_is_the_board_packages_own_directory() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("nros-board-outside");
        std::fs::create_dir_all(&dir).unwrap();
        let toml = r#"[[board]]
names = ["outside"]
platform = "freertos"
toolchain = "stable"
entry_kind = "board-run"
supported_netstacks = []
cargo_config = '''
[env]
FREERTOS_CONFIG_DIR = "${board_dir}/config"
X = "${workspace}/y"
'''
"#;
        std::fs::write(dir.join("nros-board.toml"), toml).unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_outside</name><export><nano_ros_provides kind="board" name="outside"/></export></package>"#,
        )
        .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cat = BoardCatalog::load_with_extra(&root, &[t.path().to_path_buf()]).unwrap();
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.answers_to("outside"))
            .expect("the outside board");
        let text = d.cargo_config.as_deref().unwrap();
        let abs = std::fs::canonicalize(&dir).unwrap();
        assert!(
            text.contains(&format!("{}/config", abs.display())),
            "{text}"
        );
        assert!(text.contains("${workspace}/y"), "{text}");
    }

    /// Issue 3089 -- `[board.zephyr] modules` takes a workspace-relative
    /// string as before, or `{ path = ... }`, which is anchored to the
    /// descriptor's own directory when the catalog reads it (an absolute path
    /// stays as written). An unknown key in the table form is refused.
    #[test]
    fn a_board_names_a_zephyr_module_by_path_relative_to_its_descriptor() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("nros-board-outside-zephyr");
        std::fs::create_dir_all(&dir).unwrap();
        let toml = r#"[[board]]
names = ["outside-zephyr"]
platform = "zephyr"
toolchain = "stable"
entry_kind = "zephyr-staticlib"
supported_netstacks = []
[board.zephyr]
west_board = "xiao_rp2350/rp2350a/m33"
lines = ["4.4"]
modules = ["modules/hal/nxp", { path = "../hal_rpi_pico" }, { path = "/opt/mods/x" }]
"#;
        std::fs::write(dir.join("nros-board.toml"), toml).unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_outside_zephyr</name><export><nano_ros_provides kind="board" name="outside-zephyr"/></export></package>"#,
        )
        .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cat = BoardCatalog::load_with_extra(&root, &[t.path().to_path_buf()]).unwrap();
        let d = cat
            .descriptors()
            .iter()
            .find(|d| d.answers_to("outside-zephyr"))
            .expect("the outside board");
        let modules = &d.zephyr.as_ref().unwrap().modules;
        assert_eq!(
            modules,
            &vec![
                BoardZephyrModule::Workspace("modules/hal/nxp".to_string()),
                BoardZephyrModule::Path(BoardZephyrModulePath {
                    path: normalize_lexically(&t.path().join("hal_rpi_pico"))
                        .display()
                        .to_string()
                }),
                BoardZephyrModule::Path(BoardZephyrModulePath {
                    path: "/opt/mods/x".to_string()
                }),
            ]
        );
        let bad = toml.replace("{ path = \"/opt/mods/x\" }", "{ dir = \"/opt/mods/x\" }");
        std::fs::write(dir.join("nros-board.toml"), bad).unwrap();
        assert!(BoardCatalog::load_with_extra(&root, &[t.path().to_path_buf()]).is_err());
    }

    /// RFC-0135 D2 -- `crate_path` is relative to the definition's own
    /// directory and defaults to it. Every in-tree definition naming a
    /// `board_crate` resolves to exactly the old default,
    /// `packages/boards/<board_crate>`, so the rule moved nothing in tree.
    #[test]
    fn in_tree_board_crates_resolve_where_they_always_did() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let root = std::fs::canonicalize(root).unwrap();
        let cat = BoardCatalog::load_with_extra(&root, &[]).unwrap();
        let mut checked = 0;
        for d in cat.descriptors() {
            let Some(krate) = d.board_crate.as_deref() else {
                continue;
            };
            assert_eq!(
                d.crate_path_rel().as_deref(),
                Some(format!("packages/boards/{krate}").as_str()),
                "{:?}",
                d.names
            );
            checked += 1;
        }
        assert!(
            checked >= 8,
            "only {checked} in-tree definitions name a board crate"
        );
    }

    /// An outside board package's crate is its own directory (absolute), or
    /// the path it states relative to that directory.
    #[test]
    fn an_outside_board_crate_resolves_against_its_package() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("nros-board-outside");
        std::fs::create_dir_all(&dir).unwrap();
        let toml = r#"[[board]]
names = ["outside"]
platform = "freertos"
toolchain = "stable"
entry_kind = "board-run"
supported_netstacks = []
board_crate = "outside-board"

[[board]]
names = ["outside-sub"]
platform = "freertos"
toolchain = "stable"
entry_kind = "board-run"
supported_netstacks = []
board_crate = "outside-board-sub"
crate_path = "rust/sub"
"#;
        std::fs::write(dir.join("nros-board.toml"), toml).unwrap();
        std::fs::write(
            dir.join("package.xml"),
            r#"<package format="3"><name>nros_board_outside</name><export><nano_ros_provides kind="board" name="outside"/><nano_ros_provides kind="board" name="outside-sub"/></export></package>"#,
        )
        .unwrap();
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let cat = BoardCatalog::load_with_extra(&root, &[t.path().to_path_buf()]).unwrap();
        let path = |k: &str| {
            cat.descriptors()
                .iter()
                .find(|d| d.answers_to(k))
                .and_then(|d| d.crate_path_rel())
                .unwrap()
        };
        assert_eq!(path("outside"), dir.display().to_string());
        assert_eq!(
            path("outside-sub"),
            dir.join("rust/sub").display().to_string()
        );
    }
}

// RFC-0144 D2 -- the link mode against the SHIPPED cross Linux board, so the
// descriptor's own tables are what is checked.
#[cfg(test)]
mod link_mode_tests {
    use super::*;
    use nros_orchestration_ir::link_mode::LinkMode;

    fn shipped(name: &str) -> BoardDescriptor {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(3)
            .expect("repo root");
        let catalog = BoardCatalog::load(root).expect("shipped board catalog");
        crate::cmd::board_facts::resolve_board(&catalog, name)
            .unwrap_or_else(|| panic!("no shipped board `{name}`"))
            .clone()
    }

    #[test]
    fn a_static_image_keeps_the_boards_own_settings() {
        let b = shipped("linux-aarch64-musl");
        for link in [None, Some(LinkMode::Static)] {
            assert_eq!(b.cargo_config_for(link, None).unwrap(), b.cargo_config);
            assert_eq!(b.dynamic_loader_for(link).unwrap(), None);
        }
    }

    #[test]
    fn a_dynamic_image_swaps_the_target_table_and_adds_the_loader_once() {
        let b = shipped("linux-aarch64-musl");
        let text = b
            .cargo_config_for(Some(LinkMode::Dynamic), Some(Path::new("/vendor/sysroot")))
            .unwrap()
            .unwrap();
        let doc: toml::Table = toml::from_str(&text).unwrap();
        let t = &doc["target"]["aarch64-unknown-linux-musl"];
        assert_eq!(t["linker"].as_str(), Some("${zig_link}"));
        let flags: Vec<&str> = t["rustflags"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(flags.contains(&"target-feature=-crt-static"), "{flags:?}");
        assert!(!flags.contains(&"target-feature=+crt-static"), "{flags:?}");
        let loader = "link-arg=-Wl,--dynamic-linker=/lib/ld-musl-aarch64.so.1";
        assert_eq!(
            flags.iter().filter(|f| **f == loader).count(),
            1,
            "{flags:?}"
        );
        // The located sysroot reaches the link as the loader's own library
        // directories, never as `--sysroot` (which zig applies to every `-L`).
        for dir in [
            "link-arg=-L/vendor/sysroot/lib",
            "link-arg=-L/vendor/sysroot/usr/lib",
        ] {
            assert!(flags.contains(&dir), "{flags:?}");
        }
        assert!(!flags.iter().any(|f| f.contains("--sysroot")), "{flags:?}");
        // With none located, a dynamic image is refused rather than linked
        // against nothing.
        let e = b
            .cargo_config_for(Some(LinkMode::Dynamic), None)
            .unwrap_err();
        assert!(e.contains("sysroot-linux-aarch64-musl"), "{e}");
        // The rest of the board's settings stay: the C compilers cc-rs uses.
        assert_eq!(
            doc["env"]["CC_aarch64_unknown_linux_musl"].as_str(),
            Some("zig-cc")
        );
        assert_eq!(
            b.dynamic_loader_for(Some(LinkMode::Dynamic)).unwrap(),
            Some("/lib/ld-musl-aarch64.so.1")
        );
    }

    #[test]
    fn stating_a_link_mode_on_a_board_without_one_is_refused() {
        let host = shipped("linux");
        assert!(host.linux.is_none());
        assert_eq!(
            host.cargo_config_for(None, None).unwrap(),
            host.cargo_config
        );
        for m in [LinkMode::Static, LinkMode::Dynamic] {
            let e = host.cargo_config_for(Some(m), None).unwrap_err();
            assert!(e.contains("Remove `link`"), "{e}");
            assert!(host.dynamic_loader_for(Some(m)).is_err());
        }
    }
}
