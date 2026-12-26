//! RFC-0051 / phase-295 W1 — THE test matrix (single source of truth).
//!
//! Every runtime e2e lane in `nros-tests` is a **cell** of this table:
//! (platform × language × RMW × workload × kind). The parametrized matrix
//! consumers (`entry_e2e`, `workspace_features_e2e`, `realtime_sched_tasks_e2e`, …)
//! iterate [`CELLS`]; the
//! isolation allocator ([`crate::alloc`]) derives each cell's port/domain;
//! the coverage gate cross-checks `examples/fixtures.toml` against this
//! table in BOTH directions. A gap in coverage is a visible
//! [`Tier::BuildOnly`] / [`Tier::CarveOut`] row here — never an absent
//! file (the pre-295 failure mode: nobody can see a test that doesn't
//! exist).
//!
//! Rules:
//! - Carve-outs carry their REASON in the table (audit GL-0029: no
//!   tribal-memory carve-outs).
//! - New platform / language / RMW support adds cells HERE first; the
//!   matrix consumer then runs them without new test files (audit GL-0030).
//! - `Workload` values map 1:1 onto the stock-ROS-demo behavior contracts
//!   the shared checker asserts (audit GL-0031).

use crate::platform::{TestLang, TestVariant};

/// Platform axis. Extends the historical `platform.rs` QEMU set with the
/// native / emulator / hardware targets so the WHOLE lane inventory lives
/// in one axis.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PlatformId {
    /// The Linux host board over the `posix` platform. Isolation is EPHEMERAL
    /// (ports/domains picked at runtime) — the allocator's baked formula does
    /// not apply.
    ///
    /// phase-337 W8.b renamed this from `Native` (RFC-0064 R3): "native"
    /// implies any general-purpose OS, and Windows/macOS do not build. The
    /// PLATFORM is still `posix` — only the board-level promise is narrowed to
    /// what `just ci` actually exercises.
    Linux,
    /// Zephyr native_sim (NSOS host sockets).
    ZephyrNativeSim,
    /// Zephyr on QEMU MPS2-AN385 (Cortex-M3) — Zephyr's OWN IP stack over the
    /// `eth_smsc911x` driver, 32-bit.
    ///
    /// phase-337 W2 added this because "Zephyr" previously meant exactly one
    /// config: `native_sim/native/64`, where sockets are OFFLOADED to the host
    /// and the pointer width is the host's. That is a board, not a platform —
    /// and the difference is not academic. Bringing this witness up cost five
    /// real defects (a 32-bit `size_t`/`uintptr_t` header conflict, an atomics
    /// feature gated on an arch list, a staticlib with no allocator or panic
    /// handler off native_sim, a duplicated cmake feature string, and a board
    /// with no entropy device), every one of them invisible to native_sim.
    ///
    /// This used to read "cells here are C/C++ only: the pinned
    /// `zephyr-lang-rust` cannot compile for any board whose devicetree has gpio
    /// nodes (issue 0432)". **0432 was RESOLVED 2026-08-12 by phase-346 W2/W3**;
    /// the Rust leaf has built since and `zephyr_cortex_m_rust_zenoh_pubsub_e2e`
    /// runs it. Corrected phase-441 W1, which read the sentence as a constraint
    /// and had to measure it to find out otherwise. All three languages are
    /// live here.
    ZephyrQemuCortexM,
    /// Zephyr on the ST Nucleo-F767ZI (Cortex-M7F), run in its Renode twin
    /// (phase-524 W4c, RFC-0115 D4 "Breadth").
    ///
    /// The board is silicon; what the test lanes run is Renode 1.17.0's
    /// `nucleo_f767zi` platform booting the SAME ELF the bench flashes, with
    /// the zenoh link on USART3 (a host pty the router listens on as
    /// `serial/`) and the console on USART6. It is its own platform rather
    /// than a case of [`PlatformId::ZephyrQemuCortexM`] because the board's
    /// registry status rests on a cell that RUNS it: borrowing the QEMU
    /// witness would claim a boot nothing made. The one cell here is a smoke
    /// cell (boot, link up, one message heard); the family's breadth stays the
    /// QEMU witness's.
    ZephyrNucleoF767zi,
    /// FreeRTOS on QEMU MPS2-AN385 (lwIP).
    FreertosMps2,
    /// FreeRTOS POSIX simulator on the build host (phase-370).
    ///
    /// The kernel's `ThirdParty/GCC/Posix` port: FreeRTOS tasks are pthreads,
    /// the tick is a host timer signal, and the network stack is the HOST's
    /// rather than lwIP. That last one is why it is a separate witness from
    /// `FreertosMps2` and not a config of it — the RMW below it is the `posix`
    /// branch's host ddsrt, so the two exercise different halves of the family.
    ///
    /// Cells here are C/C++ only: the POSIX port has no Rust entry shape of its
    /// own, and this board carries no Rust board crate.
    FreertosPosix,
    /// NuttX on QEMU arm virt (Cortex-A7).
    NuttxArm,
    /// NuttX on QEMU rv-virt (riscv32).
    NuttxRiscv,
    /// ThreadX Linux simulation (host sockets).
    ThreadxLinux,
    /// ThreadX on QEMU riscv64 virt (NetX Duo).
    ThreadxRiscv64,
    /// Bare-metal RTIC on QEMU MPS2-AN385.
    QemuBaremetal,
    /// ARM FVP Base_RevC AEMv8-R (user-provided, issue 2802; x86_64 Linux only).
    Fvp,
    /// PX4-SITL host (the uORB middleware). Issue 0341 — expressible so the
    /// uORB axis has a home. Its cells are [`Tier::Gated`]: the hosted
    /// `px4-sitl` nightly job builds SITL and runs them (phase-521 W8 (e)).
    Px4,
    /// ChibiOS/RT on the ST Nucleo-H753ZI (STM32H743, Cortex-M7F), run in its
    /// Renode twin (Renode 1.17.0's `nucleo_h753zi`), GitHub #7726.
    ///
    /// The kernel config is a host flight firmware's (no condvars, 32-bit
    /// system time at 1 MHz). Its one image is the platform ABI conformance
    /// image, which opens no session, so it joins no DDS domain and no zenoh
    /// router. ChibiOS is GPLv3: its images run in their own job
    /// ([`PlatformId::own_lane`]) and are never published.
    ChibiosNucleoH753zi,
}

impl PlatformId {
    /// Stable index for the allocator formulas. Bounded — extending the
    /// enum extends the port/domain bands; the injectivity gate re-proves
    /// collision-freedom on every run.
    pub const fn index(self) -> u16 {
        match self {
            PlatformId::Linux => 0,
            PlatformId::ZephyrNativeSim => 1,
            PlatformId::FreertosMps2 => 2,
            PlatformId::NuttxArm => 3,
            PlatformId::NuttxRiscv => 4,
            PlatformId::ThreadxLinux => 5,
            PlatformId::ThreadxRiscv64 => 6,
            // 7 was ~~`Esp32Qemu`~~ until phase-521 W6 (RFC-0113 D5 retired the
            // board), left as a gap so no other platform's band moved. phase-524
            // W4c takes it for the Nucleo's Renode twin: it BAKES (a Runtime
            // cell), so it needs a low index (`domain_of` runs out at 11, see
            // `ZephyrQemuCortexM` below), and taking the gap moves no band.
            PlatformId::ZephyrNucleoF767zi => 7,
            PlatformId::QemuBaremetal => 8,
            // 9 was ~~`Stm32F4`~~ until phase-337 W7.a. Renumbering `Fvp`/`Px4`
            // down into the gap is free: both carry ZERO Runtime cells, so no
            // fixture image, locator or domain was ever baked from their band.
            //
            // phase-337 W2.c takes 9 for the same reason, and moves them again.
            // The index is NOT free real estate: `alloc::domain_of` gives every
            // platform a 21-wide window out of the 232 DDS domains, which fits
            // exactly 11 — so a twelfth platform at index 11 computes domain 233
            // and `domains_valid` rejects it. The scarce resource is therefore a
            // LOW index, and it belongs to platforms that actually bake. `Fvp`
            // and `Px4` still bake nothing (tier 3 / CarveOut), so their windows
            // remain unreachable arithmetic wherever they sit; a witness with
            // Runtime cells cannot say the same. If either ever gains a Runtime
            // cell that joins a DDS domain (Cyclone or XRCE), `domains_valid`
            // fails immediately — which is the right answer, because at that
            // point the window scheme is genuinely full and needs narrowing, not
            // another renumber. A uORB or zenoh cell joins none, so the gate
            // does not ask it (`alloc::has_dds_domain`, phase-542 W5).
            PlatformId::ZephyrQemuCortexM => 9,
            // phase-370 takes 10 on the rule the paragraph above states: a LOW
            // index is the scarce resource and belongs to a platform that
            // BAKES. `domain_of` is `1 + index*21 + slot*3 + lang`, so index 10
            // tops out at 231 and index 11 at 252 — 10 is the last usable slot,
            // and it was held by a tier-3 witness with zero Runtime cells.
            // `Fvp` and `Px4` move up into arithmetic that is unreachable for
            // exactly as long as they bake nothing, which is the same trade the
            // comment above already made on their behalf.
            PlatformId::FreertosPosix => 10,
            PlatformId::Fvp => 11,
            PlatformId::Px4 => 12,
            // GitHub #7726 -- above the usable domain windows, like Fvp/Px4:
            // its one image joins no DDS domain (`alloc::has_dds_domain`).
            PlatformId::ChibiosNucleoH753zi => 13,
        }
    }

    /// The `platform = "..."` token(s) `examples/fixtures.toml` spells this
    /// platform with — the SSoT for that vocabulary, in both directions
    /// ([`PlatformId::from_fixture_token`] is its inverse, gated by
    /// `fixture_token_mapping_round_trips`).
    ///
    /// It is one-to-MANY *in shape*, and today every platform spells exactly one
    /// token. ~~`Esp32Qemu`~~ was the sole exception — it carried `esp32` and
    /// `qemu-esp32-baremetal` for one platform, with no stated reason — and
    /// phase-437 W4a collapsed that under RFC-0093 R6 (a fixture platform names
    /// a FAMILY, never a board). The slice stays because callers must not
    /// assume a single token: a platform that legitimately needs two, the way
    /// `nuttx`/`nuttx-riscv` would if they were one `PlatformId`, must not
    /// require touching every call site.
    ///
    /// One home on purpose. Before phase-318 W4.d this existed only as
    /// `platform_from_str` inside `tests/matrix_fixture_coverage.rs`, and the
    /// forward direction got hand-written a second time — with the esp32
    /// bare-metal token attributed to the wrong platform. A second spelling
    /// of a mapping is the recurring defect class in this repo (CLAUDE.md "add ONE
    /// shared helper rather than a second spelling").
    pub const fn fixture_tokens(self) -> &'static [&'static str] {
        match self {
            // phase-337 W8.c — moved from `native` WITH the two other
            // token-derived vocabularies, because the token is not only a
            // token: it is also the first argument of
            // `scripts/build/fixtures-build.sh` / `workspace-fixtures-build.sh`,
            // the scope name in `fixture-make-driver.sh`, and the coordinate
            // prefix `fixture-lane.sh` greps. Renaming any one of those alone
            // would leave rows saying `linux` and the builder that produces them
            // still called with `native` — two spellings of one fact.
            //
            // The LANE (`lane=linux`, `_NROS_LANES`) and the `just` MODULE
            // (`just linux …`, see `just_module` below) followed in phase-500
            // W2. The `examples/linux/` DIRECTORY is a `dir =` value, not
            // this token; it moves in phase-500 W4.
            PlatformId::Linux => &["linux"],
            PlatformId::ZephyrNativeSim => &["zephyr"],
            // phase-337 W2.c/W2.e declared this token with NO `fixtures.toml`
            // row spelling it, because the board was built by the west leaves
            // lane off its own bash matrix. phase-350 W1 gave that lane rows, so
            // three `builder = "west"` rows spell it now (the mps2 talker
            // witness, one per language).
            //
            // Those rows are why the token is not just cosmetic: the witness
            // leaves spell the SAME `dir`, `lang` and `rmw` as their native_sim
            // siblings, so putting both boards under `zephyr` would give two
            // distinct rows one coordinate — and a coordinate is what every
            // lane-scoped build and the whole staleness gate select on.
            PlatformId::ZephyrQemuCortexM => &["zephyr-cortex-m"],
            // phase-524 W4c -- a token of its own, for the reason the
            // ZephyrQemuCortexM comment above gives: its one row spells the
            // same `dir`, `lang` and `rmw` (`examples/zephyr/c/talker`, c,
            // zenoh) as the native_sim and mps2 talker rows, so a shared token
            // would give distinct rows one coordinate.
            PlatformId::ZephyrNucleoF767zi => &["zephyr-nucleo-f767zi"],
            PlatformId::FreertosMps2 => &["freertos"],
            // A token of its own, for the reason the ZephyrQemuCortexM comment
            // above gives: the witness leaves spell the same `lang` and `rmw`
            // as their mps2 siblings, so one shared token would give two
            // distinct rows one coordinate — and a coordinate is what every
            // lane-scoped build and the staleness gate select on.
            PlatformId::FreertosPosix => &["freertos-posix"],
            PlatformId::NuttxArm => &["nuttx"],
            PlatformId::NuttxRiscv => &["nuttx-riscv"],
            PlatformId::ThreadxLinux => &["threadx-linux"],
            PlatformId::ThreadxRiscv64 => &["threadx-riscv64"],
            // RFC-0093 R6 — the FAMILY, not the board. The board is
            // `mps2-an385-baremetal`; `baremetal` is free because this is the
            // only bare-metal family.
            PlatformId::QemuBaremetal => &["baremetal"],
            PlatformId::Fvp => &["fvp"],
            // No `fixtures.toml` row spells this today: the PX4 Runtime cell is
            // built by its own job ([`PlatformId::own_lane`]), not the manifest.
            // The token is still declared: the vocabulary has to name every
            // platform, or a lane that later gains PX4 fixtures selects nothing
            // for them and looks fast rather than broken.
            PlatformId::Px4 => &["px4"],
            // The family; one board today.
            PlatformId::ChibiosNucleoH753zi => &["chibios"],
        }
    }

    /// The `just` module that owns this platform's build/test verbs — the one a
    /// CI job runs as `just <module> …`.
    ///
    /// A THIRD vocabulary after `PlatformId` and the fixtures.toml tokens, so it
    /// lives here with the other two rather than being hand-listed in a workflow
    /// yml, where nothing would notice it going stale. `nightly.yml`'s platform
    /// list was hand-written exactly that way.
    ///
    /// Not injective: `NuttxArm` and `NuttxRiscv` share `nuttx` (which owns
    /// `build-riscv-*`), and `Fvp` is built by `just zephyr build-fvp-*`. Callers
    /// that need a job list must dedupe.
    pub const fn just_module(self) -> &'static str {
        match self {
            // phase-500 W2 — the module was `native` until the maintainer's
            // 2026-10-14 ruling (native = any general-purpose host; the host
            // build is Linux-only). The old spelling survives one cycle as a
            // deprecated root forwarder; this answer is the real name.
            PlatformId::Linux => "linux",
            // All three are `just zephyr …` — one module, three boards. That is
            // the RFC-0064 shape working as intended: a board is a conf bundle
            // under a family's recipes, not a namespace of its own.
            PlatformId::ZephyrNativeSim
            | PlatformId::Fvp
            | PlatformId::ZephyrQemuCortexM
            | PlatformId::ZephyrNucleoF767zi => "zephyr",
            // One module, two boards — the RFC-0064 shape, same as the three
            // Zephyr witnesses above. `just freertos build-posix-*` owns it.
            PlatformId::FreertosMps2 | PlatformId::FreertosPosix => "freertos",
            PlatformId::NuttxArm | PlatformId::NuttxRiscv => "nuttx",
            PlatformId::ThreadxLinux => "threadx_linux",
            PlatformId::ThreadxRiscv64 => "threadx_riscv64",
            PlatformId::QemuBaremetal => "qemu",
            PlatformId::Px4 => "px4",
            PlatformId::ChibiosNucleoH753zi => "chibios",
        }
    }

    /// The dedicated CI job that runs this platform's Runtime cells, for a
    /// platform no tier cover may select (phase-542 W5).
    ///
    /// The lane scope is a property of the LANE (issue 1758): tiers 1, 2 and the
    /// nightly cover leave such a platform out of their pools
    /// (`ci_lane::pool`), so `NROS_TEST_COORDS` never names it and its tests
    /// `lane_skip!` there by coordinate; the named job runs them with no
    /// coordinate scope at all. Its build is the job's own recipe, not a
    /// `fixtures.toml` row, which is why the fixture-coverage gates exempt it
    /// by this declaration and not by a name written in each gate.
    ///
    /// `Px4`: the SITL build needs PX4's own upstream Python requirements, which
    /// the self-hosted tier runners deliberately do not carry (maintainer ruling
    /// 2026-11-03, `nightly.yml`), so the hosted `px4-sitl` job is the only lane
    /// that can build and run it. `ci_lane`'s
    /// `own_lane_platforms_are_in_no_tier_and_their_job_runs_them` holds the job to this.
    pub const fn own_lane(self) -> Option<OwnLane> {
        match self {
            PlatformId::Px4 => Some(OwnLane {
                workflow: ".github/workflows/nightly.yml",
                job: "px4-sitl",
                recipe: "just px4 test-sitl-example",
            }),
            // GitHub #7726 -- ChibiOS is GPLv3: its images stay in one job that
            // builds and runs them and publishes nothing
            // (`check-chibios-images-never-published`), never in a tier pool
            // whose shards are packed and uploaded between jobs.
            PlatformId::ChibiosNucleoH753zi => Some(OwnLane {
                workflow: ".github/workflows/nightly.yml",
                job: "chibios-twin",
                recipe: "just chibios test-conformance",
            }),
            _ => None,
        }
    }

    /// `examples/fixtures.toml` `platform` string → matrix platform. Inverse of
    /// [`PlatformId::fixture_tokens`].
    pub fn from_fixture_token(s: &str) -> Option<PlatformId> {
        PlatformId::ALL
            .iter()
            .copied()
            .find(|p| p.fixture_tokens().contains(&s))
    }

    pub const ALL: &'static [PlatformId] = &[
        PlatformId::Linux,
        PlatformId::ZephyrNativeSim,
        PlatformId::ZephyrQemuCortexM,
        PlatformId::ZephyrNucleoF767zi,
        PlatformId::FreertosMps2,
        PlatformId::FreertosPosix,
        PlatformId::NuttxArm,
        PlatformId::NuttxRiscv,
        PlatformId::ThreadxLinux,
        PlatformId::ThreadxRiscv64,
        PlatformId::QemuBaremetal,
        PlatformId::Fvp,
        PlatformId::Px4,
        PlatformId::ChibiosNucleoH753zi,
    ];
}

/// A dedicated CI job, named by [`PlatformId::own_lane`].
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct OwnLane {
    /// The workflow file, relative to the repository root.
    pub workflow: &'static str,
    /// The job's id in that workflow.
    pub job: &'static str,
    /// The `just` invocation the job runs, which builds and then tests.
    pub recipe: &'static str,
}

/// RMW axis.
///
/// Issue 0341 — `Uorb` is declared supported in ARCHITECTURE §2
/// (`rmw-{zenoh,xrce,cyclonedds,uorb}`) with a real crate
/// (`packages/rmw/uorb/nros-rmw-uorb`) and example
/// (`packages/testing/nros-px4-register-check`), so it
/// must be *expressible* in the matrix. It carries a documented CarveOut cell
/// rather than a Runtime lane: uORB runs inside a PX4-SITL build that no CI
/// runner here provides. An expressible-but-carved-out axis is honest; an
/// inexpressible one hides the gap.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Rmw {
    Zenoh,
    Cyclonedds,
    Xrce,
    Uorb,
    /// GitHub #7695 -- the local-only backend: every endpoint in one image.
    Local,
}

impl Rmw {
    pub const fn index(self) -> u16 {
        match self {
            Rmw::Zenoh => 0,
            Rmw::Cyclonedds => 1,
            Rmw::Xrce => 2,
            Rmw::Uorb => 3,
            Rmw::Local => 4,
        }
    }
}

/// Language axis. `Mixed` exists only for `Kind::Workspace` cells.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Lang {
    Rust,
    C,
    Cpp,
    Mixed,
}

impl Lang {
    /// Maps onto the historical [`TestLang`] port multiplier, extended
    /// with a fourth column for `Mixed` (the injectivity gate caught the
    /// original share-the-rust-slot idea colliding on platforms that run
    /// BOTH a rust and a mixed workspace cell — e.g. zephyr EntryPubsub).
    pub const fn port_index(self) -> u16 {
        match self {
            Lang::Rust => 0,
            Lang::C => 1,
            Lang::Cpp => 2,
            Lang::Mixed => 3,
        }
    }

    pub const fn as_test_lang(self) -> TestLang {
        match self {
            Lang::Rust | Lang::Mixed => TestLang::Rust,
            Lang::C => TestLang::C,
            Lang::Cpp => TestLang::Cpp,
        }
    }

    /// The axis token — the spelling used in fixture paths, cell labels and
    /// failure messages.
    ///
    /// phase-373 W3: eight tests carried a byte-identical private ~~`lang_str`~~
    /// for this. A pure mapping over an enum this crate owns belongs on the
    /// enum, where a new variant makes the compiler ask about it once rather
    /// than leaving eight copies to be found by hand.
    ///
    /// Note this is deliberately NOT `Display`: the sibling `Rmw` mapping is
    /// genuinely ambiguous (`Cyclonedds` is spelled `"cyclone"` by the native
    /// example consumers and `"cyclonedds"` by `zephyr.rs`), and giving one
    /// axis a blessed `Display` while its neighbour keeps per-consumer
    /// spellings would imply an agreement that does not exist.
    pub const fn as_str(self) -> &'static str {
        match self {
            Lang::Rust => "rust",
            Lang::C => "c",
            Lang::Cpp => "cpp",
            Lang::Mixed => "mixed",
        }
    }
}

/// Workload axis — each value is a stock-ROS-demo behavior contract the
/// shared checker knows how to assert (RFC-0051 §2).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Workload {
    Pubsub,
    Service,
    Action,
    /// Workspace Entry boot + pubsub delivery (the `zephyr_entry` class).
    EntryPubsub,
    CustomMsg,
    Logging,
    Qos,
    Params,
    Lifecycle,
    Safety,
    RealtimeSchedTasks,
    Multihost,
    /// Launch/model `<remap>` + `~` private names reach the WIRE remapped
    /// (phase-306 W4, issue 0255).
    Remap,
    /// RFC-0065 D5 amendment (issue 1511) — an image's declared
    /// `before_boot` step runs before its node registers, with the entry
    /// still generated. Single entry, no peer: the node's own log says so.
    BeforeBoot,
    /// Platform-ABI capability, no messaging: two tasks spawned through
    /// `nros_platform_task_init` prove `errno` is PER-THREAD (issue 0680).
    /// Single image, self-contained, no peer.
    Errno,
    /// issue 1384 — a node created through `rclc_executor_node_init` (bound to
    /// an executor, `support` left NULL on purpose) BOOTS: it creates its guard
    /// condition, its eager publisher and its timer, and publishes.
    ///
    /// Its own workload rather than a case of [`Workload::Pubsub`], for the
    /// same reason [`Workload::Errno`] is not one: there is no peer and nothing
    /// to deliver to. The subject is the node→executor BINDING, which fails
    /// entirely inside one process — `rclc_publisher_init_default` answered
    /// `RCL_RET_NOT_INIT` for four phases and the only in-tree caller
    /// (`examples/linux/c/custom-platform`) was a build-only fixture, so
    /// nothing ran the binary and nothing saw it. A pubsub cell would not have
    /// caught it either: every pubsub example uses the LEGACY
    /// `rclc_node_init_default`, which was never affected.
    ExecutorBoundNode,
    /// issue 2452 — a session whose LINK the application supplies
    /// (`rclc_set_custom_transport`, a `custom/…` locator) OPENS through it and
    /// closes it: `open`, `write`, `read` and `close` each fire, and the image
    /// exits 0 only then (`examples/linux/c/custom-transport-loopback`).
    ///
    /// Its own value rather than a [`Config::CustomTransport`] case of
    /// [`Workload::Pubsub`]: a configured pubsub cell is a talker/listener PAIR
    /// from a language workspace, and this is one image whose subject is the
    /// link's lifecycle, not delivery. The example's row was build-only, and
    /// the session refused before the transport's `open` ever ran.
    CustomLink,
    /// issue 1795 — the RTOS TYPED CARRIER build road
    /// (`nros_components_register_node(... TYPED DEPLOY <rtos>)`) produces an
    /// image that BOOTS and publishes. Its own workload because its subject is
    /// the road, not delivery: the carrier synthesises a C++ entry holding the
    /// component's node as a static object, and that link failed twice (issues
    /// 1742, 1753) while every RTOS C/C++ cell took `nano_ros_entry()`. No peer;
    /// the image's own publish line is the evidence.
    TypedCarrier,
    /// phase-511 A6 — the `nros::main!()` BOOT ROAD on a board with no RTOS:
    /// the macro emits the reset vector, `BoardEntry::run_with_deploy`,
    /// `init_hardware` and `Executor::open`, and an image built only from
    /// `nros::main!()` plus a node reaches the open.
    ///
    /// Its own workload on [`Workload::TypedCarrier`]'s reasoning: the subject
    /// is the road, not delivery. The fixture's node has no publisher and the
    /// cell has no peer, so an `EntryPubsub` cell here would claim a delivery
    /// nothing checks (phase-510 W3 retiered eleven cells for that gap).
    BoardEntryBoot,
    /// #6499 -- a C app that imports its board with `nano_ros_use_board()`
    /// links the nano-ros runtime and boots to `main`. Its own workload on
    /// [`Workload::BoardEntryBoot`]'s reasoning: the subject is the IMPORT
    /// road (the board package's conf, overlay and runner reaching an app that
    /// states none of them), not delivery. No peer; the image's own line is
    /// the evidence. The FVP board-import smoke is the one image.
    BoardImport,
    /// phase-381 — READ the ROS graph. The node enumerates a live stock
    /// `rmw_zenoh_cpp` peer and is compared against `ros2 node list`.
    ///
    /// Its own workload because it is the only one whose subject is DISCOVERY
    /// rather than delivery: every other cell asks "did the message arrive",
    /// this one asks "can we see who is there", and the two fail for different
    /// reasons.
    Graph,
    /// phase-433 W6 — what a node ADVERTISES about itself, cross-checked
    /// against what a live ROS 2 peer reads for the same entities: matched
    /// counts, the publisher GID, the actual-QoS read-back (issue 0823) and
    /// `get_serialization_format`.
    ///
    /// Its own workload for the same reason [`Workload::Graph`] is: the
    /// subject is neither delivery nor discovery but SELF-REPORT. Every slot
    /// in it is one nobody can check from inside one process — a matched count
    /// is a statement about a peer, a GID's whole purpose is that another
    /// participant recognises it, and a granted QoS is only interesting where
    /// it differs from the requested one.
    ///
    /// The matrix cell `(Linux, Cpp, Zenoh, AdvertisedState, Workspace)` asks
    /// the C++ publisher's upstream-shaped forms of two of these, with a
    /// nano-ros peer: the zero-argument subscription count, read from the
    /// graph while one of two topics has a subscriber, and the gid.
    AdvertisedState,
    /// phase-433 W6 — a QoS STATUS EVENT fires and we report it. The node
    /// registers `on_liveliness_changed` and a stock ROS 2 peer's `@ros2_lv`
    /// liveliness token is what changes state.
    ///
    /// Its own workload rather than a case of [`Workload::Qos`]: that one is
    /// about the PROFILE a peer reads back off our endpoint (`qos_override_e2e`
    /// reads `ros2 topic info --verbose`), a static property settled at
    /// creation. This one is about a NOTIFICATION raised later, by a remote
    /// entity's state change, through four vtable slots the profile lanes never
    /// touch. They fail for entirely different reasons.
    QosEvents,
    /// RFC-0154 D9 (GitHub #6656) — the chain-merges example: same-rate and
    /// multi-rate merges, an external event source, and two unrelated chains
    /// on one core, then inside reservations. One workspace, two bringups;
    /// the cell's evidence is every merged output and both chains delivering.
    ChainMerges,
    /// phase-482 W3 — a ported ROS 2 program RUNS: an upstream C++ source,
    /// vendored unmodified (`int main(int argc, char** argv)` included), built
    /// against nano-ros with only the build glue changed, publishes.
    ///
    /// Its own workload rather than a case of [`Workload::Pubsub`] because the
    /// subject is the PORT, not delivery: what fails here is a build road that
    /// cannot reach a ported `main` (no entry on a board whose startup calls
    /// `nros_app_main`), a TU that never sees the locator the board bakes (a
    /// Zephyr guest dialling its own loopback), or a toolchain that compiles the
    /// ported file freestanding. A pubsub example is written FOR nano-ros and
    /// meets none of those. The sources are `examples/templates/*-port*`.
    ///
    /// This value is `cpp-port-minimal-publisher`. The other two port
    /// templates are their own values, [`Workload::PortSmoke`] and
    /// [`Workload::PortMonitor`], because a cell is one coordinate and the three
    /// assert different behaviour.
    Port,
    /// phase-482 W3 — `examples/templates/rclcpp-compat-smoke`, ported
    /// unmodified: an `rclcpp::Node` subclass whose `main` drives a
    /// `rclcpp::spin_some` + `std::this_thread::sleep_for` loop, publishing
    /// `std_msgs/Int32` and, through `diagnostic_updater::Updater`, a
    /// `DiagnosticArray`. A host `int32-sink` must RECEIVE the Int32 topic and
    /// a host diagsink must receive the diagnostics task.
    ///
    /// A [`Workload::Port`] sibling rather than a case of it: it reaches the
    /// two pieces of the hosted C++ library the tutorial publisher never
    /// touches, `std::this_thread::sleep_for` and `std::chrono::steady_clock`,
    /// which the updater's rate limit reads. On FreeRTOS both reach newlib
    /// calls the board did not provide until this cell ran.
    PortSmoke,
    /// phase-482 W3 — `examples/templates/topic-state-monitor-port`, ported
    /// unmodified: two capturing-lambda subscriptions feed a per-topic
    /// liveness report on `/diagnostics`. The cell must see each watched topic
    /// reported STALE while no peer publishes, and LIVE (with the peer's value)
    /// once the host `int32-source` publishes both topics.
    ///
    /// Its own value because its subject is the SUBSCRIBE half of a ported
    /// node (capturing lambdas, dispatch from `rclcpp::spin_some`) plus a
    /// monotonic clock that really advances. The stale-then-live order is what
    /// keeps that honest: a clock stuck at zero reports every topic live
    /// whether or not anything arrived.
    PortMonitor,
    /// phase-518 W4 — `examples/templates/ament-workspace-port`: a stock
    /// ament_cmake package (a `SHARED` component library with its own
    /// `include_directories` and compile definition, and a plain
    /// `add_executable` that links it with the plain signature) built through
    /// the ament road on posix, FreeRTOS and Zephyr. A host `int32-sink` must
    /// receive its Int32 topic.
    ///
    /// Its own value because its subject is the BUILD shape, which the other
    /// port templates do not reach: each of them is one source handed to
    /// `nano_ros_add_executable` by hand, so none tested the CMake verbs a
    /// ported workspace's own `CMakeLists.txt` writes on a board.
    PortWorkspace,
    /// issue 1036 — a console-less image exhausts its executor arena on
    /// purpose, and the boot report it leaves in RAM names the shortfall and
    /// the knob. The record is dumped from the halted guest and decoded with
    /// `scripts/read-boot-report.py`, the tool an operator runs on a board.
    ///
    /// Its own value because nothing is delivered and nothing prints: the
    /// image has no console, which is the condition the record exists for.
    /// The verdict is read out of memory, not out of a stream.
    BootReport,
    /// phase-521 W7 (RFC-0113 D2) — an idle image wakes only for its
    /// deadlines. The image holds one subscription nobody publishes to and one
    /// 1 s timer, counts how often the thread running its executor is switched
    /// in over five timer periods (Zephyr's user tracing hook), and prints the
    /// count with each expiry's lateness. The test bounds both.
    ///
    /// Its own value because nothing is delivered: the subject is how often
    /// the executor woke while nothing happened, which a pubsub cell cannot
    /// see — a 10 ms slice delivers every sample just as well.
    IdleWake,
    /// phase-544 W2 (issue 2273) -- the contract-violation channel on an
    /// emulated core: `examples/workspaces/violation-cpp`, whose handler
    /// overruns its contracted 50 ms path once before arming (counted, not
    /// stored) and once after (one stored `max-latency-runtime` verdict, read
    /// off the console the drain hook writes).
    ///
    /// Its own value because nothing is delivered: the subject is the
    /// monitor's arming and its latency measurement on the target's own
    /// timer, which a pubsub cell never exercises. The native_sim image of
    /// the same workspace runs on the host's clock, which is why the cell is
    /// the QEMU one (the board's verdicts were taken on a Cortex-M).
    ViolationChannel,
    /// issue 2389 -- a session open honours its connect budget. The image
    /// states `connect_timeout_ms` and is booted twice with no router: once
    /// against a port nothing accepts, once against a listener that accepts
    /// the TCP connect and never sends a byte. Each must end in
    /// `ConnectionFailed` within the budget, with a console line naming it.
    ///
    /// Its own value because the subject is a FAILURE and how long it takes:
    /// nothing is delivered, and the peer is not a router at all.
    ConnectBudget,
    /// GitHub #6820 -- the executor's lock is handed to an urgent waiter
    /// between two pieces of a less urgent level's pass tail
    /// (`packages/testing/fixtures/pass-tail-handoff`): a 10 ms timer logs its
    /// worst wait while two 20 ms ticks run on the less urgent level, and the
    /// test bounds it by one tick.
    ///
    /// Its own value because nothing is delivered: the subject is how long an
    /// urgent level waits for the executor's lock, which no delivery or
    /// dispatch marker can show.
    PassTailHandoff,
    /// GitHub #7437 -- a declarative service client that never blocks its
    /// component (`bins/async-service-client`): replies and contract timeouts,
    /// for requests sent from `tick` and from a timer callback.
    ///
    /// Its own value because the subject is when a reply callback runs and
    /// with what outcome, which a service cell's delivery marker cannot show.
    AsyncServiceClient,
}

impl Workload {
    /// Port-band offset. Pubsub/Service/Action keep the historical
    /// variant offsets (0/10/20); the workspace workloads take the
    /// 30..=110 band within each platform's lang column (stride 100 —
    /// bands never overlap the variant offsets).
    pub const fn port_offset(self) -> u16 {
        match self {
            Workload::Pubsub => 0,
            Workload::Service => 10,
            Workload::Action => 20,
            Workload::EntryPubsub => 30,
            Workload::CustomMsg => 40,
            Workload::Logging => 50,
            Workload::Qos => 60,
            Workload::Params => 70,
            Workload::Lifecycle => 80,
            Workload::Safety => 90,
            Workload::RealtimeSchedTasks => 91,
            Workload::Multihost => 92,
            Workload::Remap => 93,
            // No peer and no socket the test dials; 83 is free in every band.
            Workload::BeforeBoot => 83,
            // Needs no port: the fixture opens no socket and has no peer.
            // The offset only has to be unique within the band.
            Workload::Errno => 94,
            // Same reason as Errno: no peer dials this image.
            Workload::ExecutorBoundNode => 99,
            // issue 2452. The image dials a router the test starts on an
            // ephemeral port, so no allocated port is read; 41 is free in
            // every band.
            Workload::CustomLink => 41,
            // issue 1795. 81..=87 is free in every band (see PortSmoke below);
            // zenoh only, so the domain window is irrelevant.
            Workload::TypedCarrier => 81,
            // phase-511 A6. No peer and no socket the test dials; 82 is free
            // in every band, and the cell is zenoh only.
            Workload::BoardEntryBoot => 82,
            // #6499. No peer and no socket the test dials; 42 is free in every
            // band.
            Workload::BoardImport => 42,
            // GitHub #6656. The image dials a router the test starts on an
            // ephemeral port, so no allocated port is read; 84 is free in
            // every band (81..=87, see above).
            Workload::ChainMerges => 84,
            Workload::Graph => 95,
            Workload::AdvertisedState => 96,
            // Needs no port of its own: the fixture's peer is reached over the
            // cell's zenoh locator. Unique within the band, which is all the
            // offset has to be.
            Workload::QosEvents => 97,
            Workload::Port => 98,
            // The two other port templates (phase-482 W3). 81..=89 is free in
            // every platform's band; these do not reach the domain window
            // (`domain_of` clamps every offset past 60), and every port cell
            // is zenoh.
            Workload::PortSmoke => 88,
            Workload::PortMonitor => 89,
            // phase-518 W4. 84..=86 are free in every band; same reasoning as
            // the two above.
            Workload::PortWorkspace => 86,
            // A router port of its own: the image opens its session before
            // it registers the entity that exhausts the arena (issue 1036).
            Workload::BootReport => 87,
            // phase-521 W7. 84 and 85 are free in every band (see
            // PortWorkspace); a router or agent port of its own, because the
            // image opens a session (zenoh router, or XRCE agent).
            Workload::IdleWake => 84,
            // phase-544 W2. 85 is the last of 81..=89 free in every band; a
            // router port of its own, because the image opens a session.
            Workload::ViolationChannel => 85,
            // issue 2389. No router dials this image's slot: the test starts
            // its own listener on an ephemeral port and passes it at run time.
            // 81..=99 are all taken, so it takes 25, free in every band (the
            // variant offsets are 0/10/20) and zenoh only, so the domain
            // window is irrelevant.
            Workload::ConnectBudget => 25,
            // GitHub #6820. 43 is free in every band (40..=42 are taken); a
            // router port of its own, because the image opens a session.
            Workload::PassTailHandoff => 43,
            // GitHub #7437. 44 is free in every band (40..=43 are taken); a
            // router port of its own, because the image opens a session.
            Workload::AsyncServiceClient => 44,
        }
    }

    /// Maps the three classic variants onto the historical enum (the
    /// QEMU harness APIs still take [`TestVariant`]).
    pub const fn as_test_variant(self) -> Option<TestVariant> {
        match self {
            Workload::Pubsub => Some(TestVariant::Pubsub),
            Workload::Service => Some(TestVariant::Service),
            Workload::Action => Some(TestVariant::Action),
            _ => None,
        }
    }
}

/// Configuration axis (RFC-0051 §7a, phase-510): a build-time switch that
/// changes the MECHANISM a workload runs through, not what it observes. A cell
/// carries a SET of them (`Cell::config`), empty for the default build.
///
/// A `Workload` changes what the test asserts; a `Config` must not — a lending
/// pubsub delivers exactly what plain pubsub does. The variants are the
/// `class = "config"` rows of `.config/feature-lanes.toml`, and
/// `just check required-features-reachable` holds the two to the same set.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Config {
    /// Loan publish (`SlotLending`): the payload is written into a slot the
    /// backend lends, instead of copied from a caller buffer (issue 0814).
    Lending,
    /// A zenoh-pico session pool larger than one (`NROS_ZENOH_MAX_SESSIONS`).
    Multisession,
    /// The executor wakes through a signal fd instead of polling.
    SignalFdWake,
    /// zenoh-pico over a caller-supplied link instead of its own sockets.
    CustomTransport,
    /// The session runs over a UART instead of an IP stack: a `serial/...`
    /// (zenoh) or `custom://uart` (XRCE) locator, from which the build derives
    /// `NROS_LINK_IP=0`. Same messages, different link (phase-535 W6).
    Serial,
    /// The RTIC entry framework on a bare-metal board (the image's
    /// `framework = "rtic"`): `nros::main!` emits a `#[rtic::app]` that runs the
    /// launch's nodes on one RTIC task. Same nodes, different entry
    /// (phase-535 W6).
    Rtic,
    /// zenoh-pico with the multicast transport and scouting compiled in
    /// (`NROS_ZENOH_MULTICAST_TRANSPORT=1`), so a peer-mode session needs no
    /// router. Same messages, no router (phase-535 W6, issue 0711).
    PeerMode,
    /// Zephyr CTF tracing with callback tracing on (`CONFIG_TRACING_CTF`,
    /// `NROS_TRACE_CALLBACKS`): the executor's callback markers reach the CTF
    /// stream as `app_marker` events. Same sched tasks, traced (issue 2766).
    Ctf,
    /// The image takes its wall clock from a zenoh-hlc timestamp on a sample
    /// it receives, else falls back to the platform after the settle time
    /// (`[knobs.clock] source = "zenoh-hlc,platform"`). Same pair, the clock
    /// resolved before the first spin (phase-582 W1c-2).
    ClockHlc,
    /// The image takes its wall clock from an SNTP server that never answers,
    /// then the platform (`source = "sntp,platform"`): boot waits out the
    /// attempts before the first spin, and the timers must not replay that
    /// wait (phase-582 W1c-2).
    ClockSntp,
    /// The image takes its wall clock from an SNTP server the test runs on
    /// loopback and re-queries it every 500 ms
    /// (`clock.sntp_resync_interval_ms`): after the server's time steps, the
    /// stamps follow within one interval (RFC-0141 D5, phase-582 W3).
    ClockSntpResync,
    /// The same, with the re-query interval at its default 0: one exchange at
    /// boot, so a later step of the server's time never reaches the stamps
    /// (RFC-0141 D5's negative case).
    ClockSntpOnce,
    /// The image takes its wall clock from the board's hook
    /// (`[knobs.clock] source = "board"`), here a stub board answering one
    /// fixed instant: `Clock::system()` and the source stamps follow it
    /// (phase-582 W1d, RFC-0141 D2).
    ClockBoard,
    /// `source = "sntp,platform"` with `epoch_failure = "halt"` and no SNTP
    /// server: Zephyr's `platform` has no wall clock and does not answer, so
    /// the image HALTS at boot with the resolver's message instead of running
    /// unstamped (issue 2839). Before, `platform` always answered, and `halt`
    /// could never fire on a list that ended in it.
    ClockHalt,
    /// GitHub #6820 -- the image is built with `executor.measure_whole_tail`:
    /// the executor holds its lock across a pass's whole tail, so an urgent
    /// level waits for every piece. The negative control of
    /// [`Workload::PassTailHandoff`], measurement only.
    MeasureWholeTail,
}

impl Config {
    pub const fn as_str(self) -> &'static str {
        match self {
            Config::Lending => "lending",
            Config::Multisession => "multisession",
            Config::SignalFdWake => "signal-fd-wake",
            Config::CustomTransport => "custom-transport",
            Config::Serial => "serial",
            Config::Rtic => "rtic",
            Config::PeerMode => "peer-mode",
            Config::Ctf => "ctf",
            Config::ClockHlc => "clock-hlc",
            Config::ClockSntp => "clock-sntp",
            Config::ClockSntpResync => "clock-sntp-resync",
            Config::ClockSntpOnce => "clock-sntp-once",
            Config::ClockBoard => "clock-board",
            Config::ClockHalt => "clock-halt",
            Config::MeasureWholeTail => "measure-whole-tail",
        }
    }
}

/// What the cell exercises.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Single-node example pair (talker/listener, server/client).
    Example,
    /// Entry-pkg workspace (`nros ws` shape, launch-driven).
    Workspace,
    /// nano-ros node against a REAL ROS 2 peer.
    Interop,
    /// Declarative bridge chains.
    Bridge,
}

/// Coverage tier — the load-bearing part of the table.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Tier {
    /// A runtime e2e lane exists (or must exist — the consumer runs it).
    Runtime,
    /// Compiles/links as a build-stage fixture; no runtime lane yet. The
    /// string says what unlocks it.
    BuildOnly(&'static str),
    /// Deliberately unsupported / not applicable. The string is the
    /// recorded reason (audit GL-0029).
    CarveOut(&'static str),
    /// A runtime test exists and its consumer binds it, but it runs only in
    /// the lane the string names, which no CI tier selects: the prerequisite
    /// is one no CI runner provisions (the FVP model, the PX4 `.msg` tree).
    /// The tier covers skip it, so no tier claims what it cannot run (issue
    /// 0232's false green), and `BuildOnly` would say no test exists, which is
    /// false the other way (RFC-0051 §7c, phase-511).
    Gated(&'static str),
}

/// One cell of the matrix.
///
/// Issue 0327 — the ROS **edition** (ARCHITECTURE §2's third axis) is
/// deliberately NOT a `Cell` field: it is a PER-RUN GLOBAL, not a per-cell
/// dimension. A run targets one edition via `NROS_ROS_EDITION`
/// (`ros_env::test_edition()`, default `jazzy`) and executes the whole matrix
/// against it — there is no "jazzy pubsub" vs "humble pubsub" as distinct cells
/// in one run, so folding edition into `Cell` would multiply every row ×N
/// editions with no per-cell distinction. Edition coverage (which editions run,
/// and the humble/iron `rmw_zenoh_cpp` carve-out) is documented in
/// `examples/README.md`'s coverage matrix + ARCHITECTURE §2, not enumerated
/// here. (The prior silence about which kind of axis edition was is what let the
/// per-cell `ros_editions_*` files drift from RFC-0051.)
#[derive(Copy, Clone, Debug)]
pub struct Cell {
    pub platform: PlatformId,
    pub lang: Lang,
    pub rmw: Rmw,
    pub workload: Workload,
    pub kind: Kind,
    pub tier: Tier,
    /// The build configurations the cell's image is built with (RFC-0051
    /// §7a). Empty is the default build; a configured cell is backed by a
    /// fixture row that enables them and asserts what they are for.
    pub config: &'static [Config],
}

impl Cell {
    /// This cell, built with `config` (RFC-0051 §7a).
    pub const fn with(self, config: &'static [Config]) -> Cell {
        Cell { config, ..self }
    }
}

const fn cell(
    platform: PlatformId,
    lang: Lang,
    rmw: Rmw,
    workload: Workload,
    kind: Kind,
    tier: Tier,
) -> Cell {
    Cell {
        platform,
        lang,
        rmw,
        workload,
        kind,
        tier,
        config: &[],
    }
}

/// A thing the test-tier tooling can treat as a matrix cell, whichever list it
/// came from (issue 0352 / phase-324). `matrix::CELLS` holds baked
/// self-contained cells; `crate::interop::CELLS` holds interop/bridge cells in
/// their richer shape. Both expose their underlying [`Cell`] so `ci_lane`
/// selection, coordinate derivation and coverage all iterate one type without
/// caring which list a cell belongs to.
pub trait TestCell {
    fn cell(&self) -> &Cell;
}

impl TestCell for Cell {
    fn cell(&self) -> &Cell {
        self
    }
}

// Shorthand used by the seed table below.
use Kind::*;
use Lang::*;
use PlatformId::*;
use Rmw::*;
use Tier::*;
use Workload::*;

/// W6 (2026-07-18) decided each cyclone/xrce-on-RTOS gap cell. Implement-
/// worthy cells (native rust cyclone service/action; threadx C cyclone
/// service/action; threadx C++ cyclone pubsub) are tracked in issue 0233
/// and stay BuildOnly until wired; the rest are firm CarveOuts.
const CYCLONE_RUST_RTOS_CARVE: &str =
    "cyclone-on-RTOS is C/C++ only; pure-rust image has no cyclone backend symbol (#163 class)";

/// phase-510 W3 — a workspace entry that BUILDS (its fixture row is in every
/// lane that needs it) but whose DELIVERY no test asserts: the only runtime
/// touch is `rmw_coordinate_truth`, which checks that the entry registers its
/// node on the right RMW — registration, not a sample arriving. It was
/// `Runtime` until a cell had to name the test that answers it (RFC-0051
/// §7c). Unlocked by a consumer that boots the entry and counts deliveries.
/// phase-577 W7 — a board package's example pair, built by the fixture row
/// `fixtures-manifest.py` derives from the package; nothing boots it yet.
const BOARD_EXAMPLE_BUILD: &str = "a board package's example pair, built by its derived fixture \
     row (phase-577 W7); no delivery test boots it yet";
/// Issue 2837 — a stock template as `nros new` writes it for a board, built by
/// the fixture row `fixtures-manifest.py` derives from the template list, the
/// stack-floor table and the book; nothing boots it.
const TEMPLATE_SCAFFOLD_BUILD: &str = "a stock template as `nros new` scaffolds it, built by its \
     derived fixture row (issue 2837); no test boots it";
const NO_DELIVERY_TEST: &str = "builds; only rmw_coordinate_truth boots it (node registration, \
     not delivery) — needs a consumer that asserts delivery (phase-510 W3)";
/// phase-510 W3 — `entry_e2e` claimed this cell and booted the ZENOH image:
/// its exec table is keyed without the RMW, so `build_zephyr_workspace_cpp_entry`
/// answered for the Cyclone row too, and `workspace-zephyr-cpp-cyclonedds` was
/// resolved by no test. Unlocked by a Cyclone arm in that table.
const ENTRY_E2E_IS_ZENOH_ONLY: &str = "builds; entry_e2e's exec table has no Cyclone arm (it booted \
     the zenoh image for this cell) — phase-510 W3";
/// Issue 2761 -- the FreeRTOS POSIX port image is built to prove it LINKS (an
/// entry with no board entry header, on a board linked without
/// `--gc-sections`); no consumer boots it. Unlocked by a port-template runner
/// for this board in `port_templates_e2e`.
const FREERTOS_POSIX_PORT_IS_A_LINK_CHECK: &str = "builds as a link check (entry includes no board \
     entry header, no --gc-sections); no port_templates_e2e arm boots it -- issue 2761";
/// phase-510 W5 — a `Config::Lending` cell on a backend with no loan slot.
const NO_LOAN_SLOT: &str = "the backend's vtable has no loan slot (Cyclone, XRCE, uORB): a loan \
     is refused permanently in every build (issue 0814 option 2) — nothing to run";
const XRCE_RTOS_CARVE: &str =
    "no XRCE agent-locator bake off Zephyr; rust-XRCE-on-bare-RTOS is not a shipped config";

/// The seed table (phase-295 W1): codifies the 2026-07-17 survey's REAL
/// coverage. Every pre-295 runtime lane appears as a `Runtime` cell;
/// every known gap as `BuildOnly`/`CarveOut` with its reason. The matrix
/// consumers (W3) iterate this; the fixture coverage gate cross-checks
/// it against `examples/fixtures.toml`.
// phase-522 W2 (RFC-0114 D12) — the list is GENERATED from the board
// registry's cell table, `packages/boards/board-support-cells.toml`, by
// `scripts/gen-board-support.py`. Edit the TOML and regenerate; a `cell(..)`
// typed here is refused by the registry gate.
pub const CELLS: &[Cell] = CELLS_GENERATED;
include!("matrix_cells.rs");

/// Does any cell of `p` ask a CI lane to BUILD something (Runtime or
/// BuildOnly)?
///
/// A platform whose every cell is a `CarveOut` or [`Tier::Gated`] — PX4 (its
/// SITL cells run in the hosted `px4-sitl` nightly job, and the XRCE companion
/// cell is gated on the PX4 `.msg` tree) and ESP32 (dormant, issue 1525) — has nothing for a fixture row, a
/// `just` module or a lane to produce. A gated cell is built by the lane its
/// string names, which no tier schedules. The coverage gates exempt it by
/// this PROPERTY, derived from `CELLS`, rather than by naming it a second time.
pub fn platform_is_built(p: PlatformId) -> bool {
    CELLS
        .iter()
        .any(|c| c.platform == p && matches!(c.tier, Tier::Runtime | Tier::BuildOnly(_)))
}

/// Runtime cells only — what the matrix consumers iterate.
pub fn runtime_cells() -> impl Iterator<Item = &'static Cell> {
    CELLS.iter().filter(|c| matches!(c.tier, Tier::Runtime))
}

/// The cells a test answers: [`Tier::Runtime`] plus [`Tier::Gated`]. This is
/// the domain of [`consumer_of`]; [`runtime_cells`] stays what the tier
/// covers and the fixture gates iterate, because a gated cell runs only in
/// its own lane.
pub fn answered_cells() -> impl Iterator<Item = &'static Cell> {
    CELLS
        .iter()
        .filter(|c| matches!(c.tier, Tier::Runtime | Tier::Gated(_)))
}

/// The test binary that answers each Runtime cell — RFC-0051 §7c, phase-510
/// W3 (which generalised phase-329 W1's five-file ~~`W1Consumer`~~).
///
/// Every Runtime cell has exactly ONE consumer ([`consumer_of`] is total over
/// Runtime cells, gated by `every_runtime_cell_has_a_consumer`), and every
/// consumer binds its cases to the cells it is assigned, in one of two ways:
///
/// * it DERIVES its cases from `CELLS.filter(|c| consumer_of(c) ==
///   Some(..))`, so adding a cell makes it run (the phase-329 W1 shape:
///   multihost, roundtrip, realtime sched tasks, entry, workspace features); or
/// * it hand-lists them and asserts the list with [`assert_consumer_cases`],
///   so a drift either way is a red, not a cell nobody runs.
///
/// `matrix_fixture_coverage::every_test_binary_is_a_consumer_an_interop_test_or_classified`
/// holds the other half: every `tests/*.rs` binary is a consumer, an interop
/// cell's test, or a [`NON_CELL_TESTS`] row with its reason.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Consumer {
    /// `tests/multihost_e2e.rs` — every `Multihost` cell.
    Multihost,
    /// `tests/roundtrip_xprocess_e2e.rs` — workspace `Service`/`Action`.
    Roundtrip,
    /// `tests/realtime_sched_tasks_e2e.rs` — every `RealtimeSchedTasks` cell.
    RealtimeSchedTasks,
    /// `tests/entry_e2e.rs` — the RTOS zenoh `EntryPubsub` subset + zephyr
    /// feature entries.
    Entry,
    /// `tests/workspace_features_e2e.rs` — native feature workspaces.
    WorkspaceFeatures,
    LinuxExamplePubsub,
    LinuxExampleReqresp,
    LinuxExampleExecutorBoundNode,
    /// `tests/linux_example_custom_link_e2e.rs` — issue 2452.
    LinuxExampleCustomLink,
    /// `tests/chain_merges_e2e.rs` — RFC-0154 D9's example (GitHub #6656).
    ChainMerges,
    PortTemplates,
    ZephyrCortexM,
    /// `tests/freertos_lifecycle_e2e.rs` -- a managed node on FreeRTOS QEMU is
    /// silent until active (issue 2428).
    FreertosLifecycle,
    /// `tests/zephyr_renode_twin.rs` -- the Nucleo-F767ZI's Renode smoke cell
    /// (phase-524 W4c).
    ZephyrRenodeTwin,
    Zephyr,
    RtosE2e,
    TypedCarrier,
    ParamStoreCarve,
    LinuxApi,
    ThreadxRiscv64Qemu,
    CRiscvNuttx,
    Emulator,
    DeployedNativeSystem,
    BridgeNetwork,
    FreertosPosix,
    CppCParamLiveRead,
    ParamLiveRead,
    /// `tests/loan_e2e.rs` — loan publish in a two-session process.
    LoanE2e,
    /// `tests/lending_freertos_e2e.rs` — loan publish on FreeRTOS, delivery
    /// and payload copies counted on target (phase-510 W5).
    LendingFreertos,
    /// `tests/local_rmw_image_e2e.rs` — one image on the local-only backend:
    /// pubsub and a service call delivered with no network (GitHub #7695).
    LocalRmwImage,
    /// `tests/parameters_roundtrip.rs` — the Linux C/C++ parameter examples
    /// (phase-511 A1).
    ParametersRoundtrip,
    /// `tests/qos_overrides_runtime_delivery.rs` (phase-511 A2).
    QosOverrides,
    /// `tests/custom_msg.rs` (phase-511 A3).
    CustomMsg,
    /// `tests/safety_e2e.rs` (phase-511 A4).
    Safety,
    /// `tests/logging_smoke.rs` — Logging examples on every platform that
    /// builds one (phase-511 A5).
    LoggingSmoke,
    /// `tests/baremetal_run_plan_runtime.rs` (phase-511 A6).
    BaremetalRunPlan,
    /// `tests/freertos_qemu.rs` — the mps3-an536 Cyclone C++ entry
    /// (phase-511 B1).
    FreertosQemu,
    /// `tests/fvp_runtime_ws.rs` — a [`Tier::Gated`] cell (phase-511 B2).
    FvpRuntimeWs,
    /// `tests/fvp_smoke.rs` — the board-import smoke, a [`Tier::Gated`] cell
    /// since its image became a west row (#6499).
    FvpSmoke,
    /// `tests/px4_xrce.rs` — a [`Tier::Gated`] cell (phase-511 B3).
    Px4Xrce,
    /// `tests/px4_sitl.rs` — the PX4 SITL uORB cells, [`Tier::Gated`] on the
    /// hosted `px4-sitl` nightly job (phase-521 W8 (e)).
    Px4Sitl,
    /// `tests/violation_channel_e2e.rs` -- the contract-violation channel on
    /// the Zephyr Cortex-M QEMU image (phase-544 W2).
    ViolationChannel,
    /// `tests/nano2nano.rs` -- the linux pair's `peer-mode` configuration
    /// (phase-535 W6).
    Nano2nano,
    /// `tests/zephyr_connect_budget.rs` -- a zenoh open ends at its connect
    /// budget on native_sim (issue 2389).
    ZephyrConnectBudget,
    /// `tests/freertos_pass_tail_handoff_e2e.rs` -- the executor's lock is
    /// handed to an urgent waiter between pieces of a pass tail, and its
    /// negative control (GitHub #6820).
    FreertosPassTailHandoff,
    /// `tests/freertos_async_service_client_e2e.rs` -- a declarative service
    /// client's replies and contract timeouts on FreeRTOS (GitHub #7437).
    FreertosAsyncServiceClient,
    /// `tests/zephyr_ctf_markers.rs` -- a traced native_sim sched-task image's
    /// CTF stream holds the callback markers (issue 2766).
    ZephyrCtfMarkers,
    /// `tests/zephyr_clock_resolve.rs` -- the native_sim pair's wall-clock
    /// configurations: resolved after registration, before the first spin,
    /// and owed to no timer (phase-582 W1c-2).
    ZephyrClockResolve,
    /// `tests/linux_board_clock.rs` -- a linux talker whose wall clock is the
    /// stub board's fixed instant, in Rust and C++ (phase-582 W1d).
    LinuxBoardClock,
    /// `tests/freertos_an536_board_clock.rs` -- an mps3-an536 FreeRTOS talker
    /// whose wall clock is the board's PL031 RTC, held against host UTC.
    /// GitHub #7096.
    FreertosAn536BoardClock,
    /// `tests/cpp_publisher_graph_gid_e2e.rs` -- the C++ publisher's
    /// zero-argument subscription count and both gid forms, read from a live
    /// zenoh graph and backend.
    CppPublisherGraphGid,
}

impl Consumer {
    /// Every consumer, for the gates that iterate them.
    pub const ALL: &'static [Consumer] = &[
        Consumer::Multihost,
        Consumer::Roundtrip,
        Consumer::RealtimeSchedTasks,
        Consumer::Entry,
        Consumer::WorkspaceFeatures,
        Consumer::LinuxExamplePubsub,
        Consumer::LinuxExampleReqresp,
        Consumer::LinuxExampleExecutorBoundNode,
        Consumer::LinuxExampleCustomLink,
        Consumer::ChainMerges,
        Consumer::PortTemplates,
        Consumer::ZephyrCortexM,
        Consumer::FreertosLifecycle,
        Consumer::ZephyrRenodeTwin,
        Consumer::Zephyr,
        Consumer::RtosE2e,
        Consumer::TypedCarrier,
        Consumer::ParamStoreCarve,
        Consumer::LinuxApi,
        Consumer::ThreadxRiscv64Qemu,
        Consumer::CRiscvNuttx,
        Consumer::Emulator,
        Consumer::DeployedNativeSystem,
        Consumer::BridgeNetwork,
        Consumer::FreertosPosix,
        Consumer::CppCParamLiveRead,
        Consumer::ParamLiveRead,
        Consumer::LoanE2e,
        Consumer::LendingFreertos,
        Consumer::LocalRmwImage,
        Consumer::ParametersRoundtrip,
        Consumer::QosOverrides,
        Consumer::CustomMsg,
        Consumer::Safety,
        Consumer::LoggingSmoke,
        Consumer::BaremetalRunPlan,
        Consumer::FreertosQemu,
        Consumer::FvpRuntimeWs,
        Consumer::FvpSmoke,
        Consumer::Px4Xrce,
        Consumer::Px4Sitl,
        Consumer::ViolationChannel,
        Consumer::Nano2nano,
        Consumer::ZephyrConnectBudget,
        Consumer::FreertosPassTailHandoff,
        Consumer::FreertosAsyncServiceClient,
        Consumer::ZephyrCtfMarkers,
        Consumer::ZephyrClockResolve,
        Consumer::LinuxBoardClock,
        Consumer::FreertosAn536BoardClock,
        Consumer::CppPublisherGraphGid,
    ];

    /// The test binary (`tests/<binary>.rs`).
    pub const fn binary(self) -> &'static str {
        match self {
            Consumer::Multihost => "multihost_e2e",
            Consumer::Roundtrip => "roundtrip_xprocess_e2e",
            Consumer::RealtimeSchedTasks => "realtime_sched_tasks_e2e",
            Consumer::Entry => "entry_e2e",
            Consumer::WorkspaceFeatures => "workspace_features_e2e",
            Consumer::LinuxExamplePubsub => "linux_example_pubsub_e2e",
            Consumer::LinuxExampleReqresp => "linux_example_reqresp_e2e",
            Consumer::LinuxExampleExecutorBoundNode => "linux_example_executor_bound_node_e2e",
            Consumer::LinuxExampleCustomLink => "linux_example_custom_link_e2e",
            Consumer::ChainMerges => "chain_merges_e2e",
            Consumer::PortTemplates => "port_templates_e2e",
            Consumer::ZephyrCortexM => "zephyr_cortex_m_qemu",
            Consumer::FreertosLifecycle => "freertos_lifecycle_e2e",
            Consumer::ZephyrRenodeTwin => "zephyr_renode_twin",
            Consumer::Zephyr => "zephyr",
            Consumer::RtosE2e => "rtos_e2e",
            Consumer::TypedCarrier => "typed_carrier_e2e",
            Consumer::ParamStoreCarve => "param_store_carve",
            Consumer::LinuxApi => "linux_api",
            Consumer::ThreadxRiscv64Qemu => "threadx_riscv64_qemu",
            Consumer::CRiscvNuttx => "c_riscv_nuttx_e2e",
            Consumer::Emulator => "emulator",
            Consumer::DeployedNativeSystem => "deployed_native_system_e2e",
            Consumer::BridgeNetwork => "bridge_network_e2e",
            Consumer::FreertosPosix => "freertos_posix",
            Consumer::CppCParamLiveRead => "cpp_c_param_live_read_e2e",
            Consumer::ParamLiveRead => "param_live_read_e2e",
            Consumer::LoanE2e => "loan_e2e",
            Consumer::LendingFreertos => "lending_freertos_e2e",
            Consumer::LocalRmwImage => "local_rmw_image_e2e",
            Consumer::ParametersRoundtrip => "parameters_roundtrip",
            Consumer::QosOverrides => "qos_overrides_runtime_delivery",
            Consumer::CustomMsg => "custom_msg",
            Consumer::Safety => "safety_e2e",
            Consumer::LoggingSmoke => "logging_smoke",
            Consumer::BaremetalRunPlan => "baremetal_run_plan_runtime",
            Consumer::FreertosQemu => "freertos_qemu",
            Consumer::FvpRuntimeWs => "fvp_runtime_ws",
            Consumer::FvpSmoke => "fvp_smoke",
            Consumer::Px4Xrce => "px4_xrce",
            Consumer::Px4Sitl => "px4_sitl",
            Consumer::ViolationChannel => "violation_channel_e2e",
            Consumer::Nano2nano => "nano2nano",
            Consumer::ZephyrConnectBudget => "zephyr_connect_budget",
            Consumer::FreertosPassTailHandoff => "freertos_pass_tail_handoff_e2e",
            Consumer::FreertosAsyncServiceClient => "freertos_async_service_client_e2e",
            Consumer::ZephyrCtfMarkers => "zephyr_ctf_markers",
            Consumer::ZephyrClockResolve => "zephyr_clock_resolve",
            Consumer::LinuxBoardClock => "linux_board_clock",
            Consumer::FreertosAn536BoardClock => "freertos_an536_board_clock",
            Consumer::CppPublisherGraphGid => "cpp_publisher_graph_gid_e2e",
        }
    }
}

/// Why a `tests/*.rs` binary answers no matrix cell — RFC-0051 §7c.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum NonCell {
    /// Reads repo files, or runs the `nros` CLI on in-tree inputs; no fixture.
    Static,
    /// Resolves a compile / cmake / west fixture by ID and asserts a build
    /// artifact or verdict — coordinate-free.
    CompileCheck,
    /// The docker ROS-edition axis — a per-run global, not a cell (issue 0327).
    Edition,
    /// A harness-gated target in `.config/feature-lanes.toml` (RFC-0051 §7b).
    FeatureLane,
    /// Runtime, but every coordinate it touches has a different primary
    /// consumer; the string says which, and what this one adds.
    Secondary(&'static str),
    /// Runtime over a coordinate (or a workload) the matrix does not model;
    /// the string says which. Each is a candidate cell, not an exemption.
    Unmodeled(&'static str),
    /// Runtime, but its subject is a knob, a platform contract, or one
    /// feature checked in one image — something no matrix workload describes,
    /// so it is never a cell. The string says what it probes (phase-511 D1).
    Probe(&'static str),
    /// The test's platform is dormant: every cell of it is a `CarveOut`, and
    /// every case is `#[ignore]`d with the same reason. Not debt the matrix
    /// owes while the platform sleeps; reviving a cell makes this binary its
    /// consumer, which `dormant_rows_name_a_platform_with_no_answered_cell`
    /// enforces (phase-511 B4).
    Dormant(PlatformId, &'static str),
}

/// Every `tests/*.rs` binary that is neither a [`Consumer`] nor an interop
/// cell's test, with its reason (RFC-0051 §7c, phase-510 W3). The partition is
/// gated: a binary in none of the three, or in two, fails
/// `matrix_fixture_coverage::every_test_binary_is_a_consumer_an_interop_test_or_classified`.
pub const NON_CELL_TESTS: &[(&str, NonCell)] = &[
    (
        "action_multigoal",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Action/Example — answered by linux_example_reqresp_e2e; this one asserts concurrent goals",
        ),
    ),
    (
        "action_raw_goal_e2e",
        NonCell::Secondary(
            "Linux/C/Zenoh/Action/Example — answered by linux_example_reqresp_e2e; this one asserts the raw-goal probe",
        ),
    ),
    (
        "actions",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Action/Example — answered by linux_example_reqresp_e2e",
        ),
    ),
    // GitHub #7189 -- upstream component registration beside a typed package.
    ("ament_components_workspace", NonCell::CompileCheck),
    // GitHub #7091 -- the declarative client that never waits.
    (
        "async_service_client_e2e",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Service/Workspace — answered by roundtrip_xprocess_e2e; this one asserts the reply callback and the contract's client timeouts",
        ),
    ),
    ("board_agnostic_run_plan", NonCell::CompileCheck),
    ("board_import", NonCell::CompileCheck),
    // Issue 2754 -- the generated root a real `nros build` wrote.
    ("bringup_scoped_root", NonCell::CompileCheck),
    ("board_link_archives", NonCell::Static),
    (
        "borrowed_e2e",
        NonCell::Probe("borrowed-view serdes, no RMW"),
    ),
    // GitHub #7155 -- the bounded-chain image's probe sidecar, compared with
    // the executor facts its analysis states.
    ("bounded_chain_probe", NonCell::CompileCheck),
    (
        "bridge_mixed_rmw",
        NonCell::Secondary("Linux/Rust bridge — answered by the interop cell bridge-zenoh-to-xrce"),
    ),
    ("bringup_scaffold", NonCell::Static),
    ("c_mixed_workspace", NonCell::CompileCheck),
    ("c_rosidl_refusals", NonCell::CompileCheck),
    (
        "carrier_usage_reqs",
        NonCell::Probe(
            "a TYPED component's native carrier links its library and takes the library's usage requirements (issue 2817)",
        ),
    ),
    (
        "c_xrce_api",
        NonCell::Secondary(
            "Linux/C/Xrce/Pubsub/Example — answered by linux_example_pubsub_e2e; this one exercises the C XRCE API surface",
        ),
    ),
    (
        "cli_bringup_zephyr",
        NonCell::Secondary(
            "Zephyr native_sim workspace entry boot — answered by zephyr / entry_e2e",
        ),
    ),
    // Issue 3150 -- each build road's built sizing descriptor against the
    // image's own plan or census, over the rows config/census-road-coverage.toml names.
    ("census_road_coverage", NonCell::CompileCheck),
    ("cmake_add_subdirectory", NonCell::CompileCheck),
    ("cmake_node_register_metadata", NonCell::CompileCheck),
    ("cmake_node_register_misuse", NonCell::CompileCheck),
    ("cmake_platform_matrix", NonCell::CompileCheck),
    ("component_dispatch", NonCell::FeatureLane),
    (
        "component_message_info",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; a component reads MessageInfo (issue 2349)",
        ),
    ),
    ("component_param", NonCell::FeatureLane),
    ("component_runtime", NonCell::FeatureLane),
    (
        "condvar_contract_rtos",
        NonCell::Probe("the condvar platform contract on ThreadX/FreeRTOS"),
    ),
    ("context_create_executor", NonCell::FeatureLane),
    ("contract_derived_chain_parity", NonCell::Static),
    (
        "contract_monitor_parity",
        NonCell::Probe("the contract monitor"),
    ),
    // A contracted image whose backend cannot carry /diagnostics' type still
    // registers its node: a stub cffi backend, built behind `trigger-test`.
    ("contract_reporter_unsupported_type", NonCell::FeatureLane),
    ("cpp_api_drift", NonCell::Static),
    (
        "cpp_lifecycle_node_wrapper_e2e",
        NonCell::Secondary(
            "Linux/Cpp/Zenoh/Lifecycle/Workspace — answered by workspace_features_e2e; this one asserts the rclcpp wrapper",
        ),
    ),
    ("cross_libc_precedence_gate", NonCell::CompileCheck),
    (
        "custom_transport_loopback",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example under Config::CustomTransport — a feature lane until W4 gives it a configured cell",
        ),
    ),
    ("cyclonedds_descriptors", NonCell::Static),
    ("diagnostic_verbatim", NonCell::CompileCheck),
    ("dispatch_strategy", NonCell::Static),
    ("entity_drop_under_traffic", NonCell::FeatureLane),
    ("entity_wake", NonCell::FeatureLane),
    ("entry_build", NonCell::CompileCheck),
    (
        "error_handling",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; this one asserts error paths",
        ),
    ),
    ("example_output_conformance", NonCell::Static),
    ("example_portability", NonCell::Static),
    ("example_shape", NonCell::Static),
    ("examples_fixture_coverage", NonCell::Static),
    ("exec_depend_drift_check", NonCell::Static),
    ("exec_model_matrix", NonCell::Static),
    (
        "executor",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; executor API tests",
        ),
    ),
    ("executor_arena_advisory", NonCell::FeatureLane),
    ("executor_backing_link", NonCell::CompileCheck),
    (
        "executor_sizing_e2e",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/EntryPubsub/Workspace — answered by deployed_native_system_e2e; this one asserts sizing",
        ),
    ),
    ("fixture_group_resolution", NonCell::Static),
    ("fixture_source_coverage", NonCell::Static),
    ("freertos_firmware_entry", NonCell::CompileCheck),
    (
        "freertos_libc_clock",
        NonCell::Probe("the FreeRTOS libc clock shims answer from the clock symbols"),
    ),
    (
        "freertos_heap_tlsf",
        NonCell::Probe("the FreeRTOS heap is the TLSF arena and the funnel answers its refusals"),
    ),
    (
        "freertos_malloc_lock",
        NonCell::Probe("no task runs inside another task's malloc on FreeRTOS"),
    ),
    (
        "freertos_fault_report",
        NonCell::Probe("a FreeRTOS mps2-an385 fault is named by function and line"),
    ),
    // GitHub #7719.
    (
        "freertos_companion_e2e",
        NonCell::Probe(
            "the E2E fault hook on a FreeRTOS mps2-an385 image: a refused and a judged \
             companion frame each reach it",
        ),
    ),
    (
        "freertos_posix_tick",
        NonCell::Probe("the FreeRTOS POSIX port's tick keeps host time while the tick is masked"),
    ),
    (
        "freertos_run_plan_runtime",
        NonCell::Secondary(
            "FreertosMps2/Rust/Zenoh/Pubsub/Example (same talker image) — answered by rtos_e2e",
        ),
    ),
    (
        "freertos_stack_guard",
        NonCell::Probe("the mps2-an385 FreeRTOS task stack guard catches an overflow"),
    ),
    ("generated_message_code_compiles", NonCell::CompileCheck),
    ("guard_condition_outlives_executor", NonCell::FeatureLane),
    (
        "host_connect_facts",
        NonCell::Probe(
            "a linux image's stated domain and locator sit below the environment, which warns when it overrides them (issue 2714)",
        ),
    ),
    (
        "host_env_notices",
        NonCell::Probe(
            "a linux image notices each variable it does not read once per process, refuses enforced security, and follows rcutils' console format (RFC-0140 D9)",
        ),
    ),
    (
        "hosted_pool_exhaustion_console",
        NonCell::Probe(
            "a killed hosted image keeps its pool-exhaustion diagnostics on the console (issue 2492)",
        ),
    ),
    (
        "image_config_workspace",
        NonCell::Probe("a per-image config knob reaches the image"),
    ),
    (
        "image_env_cmake_knob",
        NonCell::Probe("an `[image] env` knob reaches a cmake image"),
    ),
    ("init_api", NonCell::Static),
    ("integration_nuttx", NonCell::Static),
    ("integration_px4", NonCell::CompileCheck),
    ("interface_subset_linkage", NonCell::CompileCheck),
    (
        "isr_wake_rtos",
        NonCell::Probe(
            "an interrupt handler wakes a parked FreeRTOS, bare-metal, Zephyr, ThreadX (bare-metal and hosted) or NuttX executor (issues 2696, 2706, 2745), and a C one through a device completion (phase 579 W1b)",
        ),
    ),
    (
        "killed_run_verb",
        NonCell::Probe(
            "the `nros run` process contract: a SIGKILLed verb leaves no host image or QEMU guest (issue 2307)",
        ),
    ),
    ("lane_build_covers_run", NonCell::Static),
    ("lane_run_narrowing", NonCell::Static),
    (
        "large_msg",
        NonCell::Secondary(
            "Linux and QemuBaremetal Rust Pubsub — answered by linux_example_pubsub_e2e / emulator; this one asserts large payloads",
        ),
    ),
    ("launch_py_resolves_as_shipped", NonCell::Static),
    ("launch_synth", NonCell::Static),
    ("legacy_files_forbidden", NonCell::Static),
    (
        "linux_entry_boot",
        NonCell::Secondary(
            "Linux/Rust/EntryPubsub/Workspace boot — answered by deployed_native_system_e2e",
        ),
    ),
    ("linux_main_macro_forms", NonCell::CompileCheck),
    ("linux_main_macro_misuse", NonCell::CompileCheck),
    (
        "linux_orchestration_sched_tasks",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/RealtimeSchedTasks/Workspace — answered by realtime_sched_tasks_e2e",
        ),
    ),
    (
        "linux_start_stop_entry",
        NonCell::Probe(
            "the start/stop entry shape: a host process starts and stops a Linux image, D2 per thread",
        ),
    ),
    ("loc_budgets", NonCell::Static),
    (
        "log_arena_knob",
        NonCell::Probe("the log-arena size knob reaches the image"),
    ),
    (
        "log_dead_holder",
        NonCell::Probe("a thread that dies holding the log dispatcher is reported and released"),
    ),
    (
        "log_sink_small_stack",
        NonCell::Probe("the Zephyr log sink's stack use, held to a budget"),
    ),
    (
        "log_stress",
        NonCell::Probe("concurrent loggers and an interrupt lose no record on the Zephyr sink"),
    ),
    ("logging", NonCell::Static),
    ("macro_one_dep_resolves", NonCell::CompileCheck),
    ("matrix_fixture_coverage", NonCell::Static),
    (
        "miss_window_e2e",
        NonCell::Probe(
            "a contract's weakly-hard miss tolerance reaches a generated Rust image and its miss window reports the planted misses (#7749)",
        ),
    ),
    ("mode_variants", NonCell::Static),
    (
        "multi_node",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; several nodes in one process",
        ),
    ),
    ("multihost_partition_bake", NonCell::Static),
    ("nav2_compat", NonCell::CompileCheck),
    ("negative_diagnostic_registry", NonCell::Static),
    ("no_local_axis_tables", NonCell::Static),
    ("non_goals_grep", NonCell::Static),
    (
        "nuttx_nsh_env",
        NonCell::Probe(
            "NSH `set` reaching nano-ros' run-time environment reader (`<nros/env.h>`) in a NuttX arm-virt task",
        ),
    ),
    (
        "nvidia_ivc_mock_wire_format",
        NonCell::Probe("the IVC mock link transport wire format, no RMW"),
    ),
    ("on_violation_lowering", NonCell::Static),
    ("orchestration_composable", NonCell::Static),
    ("orchestration_conditionals", NonCell::Static),
    ("orchestration_e2e", NonCell::Static),
    ("orchestration_includes", NonCell::Static),
    ("orchestration_set_remap_env", NonCell::Static),
    (
        "orchestration_sched_tasks_freertos",
        NonCell::Secondary(
            "FreertosMps2/Rust/Zenoh/RealtimeSchedTasks/Workspace — answered by realtime_sched_tasks_e2e",
        ),
    ),
    (
        "out_of_tree_rmw_e2e",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/EntryPubsub/Workspace — answered by deployed_native_system_e2e; this one asserts the image's backend is a workspace provider nano-ros does not know (RFC-0071 D16)",
        ),
    ),
    (
        "out_of_tree_rmw_zephyr_e2e",
        NonCell::Secondary(
            "ZephyrNativeSim/Rust/Zenoh/EntryPubsub/Workspace — answered by zephyr; this one asserts the image's backend is a workspace provider nano-ros does not know, on the west road (RFC-0071 D16 step 3)",
        ),
    ),
    (
        "image_features_shared_configure",
        NonCell::Probe(
            "every C/C++ workspace image gets a cmake configure of its own, built and sized with its own capability axes (issue 2702)",
        ),
    ),
    ("output_marker_gate", NonCell::Static),
    (
        "owned_entry_census_fold",
        NonCell::Probe(
            "an owned entry with two programs on a cross board is sized for the larger program, from both programs' censuses (RFC-0071 D20, RFC-0100 D12)",
        ),
    ),
    (
        "owned_entry_run_verb",
        NonCell::Probe(
            "`nros run` resolves and runs a named owned entry's own executable (RFC-0071 D19)",
        ),
    ),
    (
        "param_service_heap",
        NonCell::Probe(
            "the RTOS allocators' per-node service term: five parameter-serving nodes fit the derived ThreadX byte pool and FreeRTOS heap with bytes left free (issue 2812)",
        ),
    ),
    (
        "peer_session_loopback_e2e",
        NonCell::Probe(
            "zenoh-pico same-session loopback: pub/sub and a service call on ONE peer-mode session with no router and no peer (#7614)",
        ),
    ),
    ("pkg_index", NonCell::CompileCheck),
    ("platform", NonCell::Static),
    ("platform_header_compile", NonCell::CompileCheck),
    (
        "pool_exhaustion_threadx_linux",
        NonCell::Probe("session-pool exhaustion on ThreadX-Linux"),
    ),
    // GitHub #6037 -- the E2E safety tail across nano-ros versions.
    (
        "safety_tail_pairs",
        NonCell::Probe(
            "the E2E safety tail across versions: old/new senders and receivers over one router",
        ),
    ),
    (
        "sched_task_pool_refusal_threadx_linux",
        NonCell::Probe(
            "the ThreadX byte pool refuses at boot a task stack no sizing descriptor states, naming the knob (issue 2732)",
        ),
    ),
    // Issue 2640 -- the metadata probe's sidecars of a built workspace.
    ("probe_seeds_workspace", NonCell::CompileCheck),
    (
        "graph_query_parity",
        NonCell::Probe(
            "one graph queried through the C, C++ and Rust component surfaces in one image",
        ),
    ),
    ("px4_bridge_compile", NonCell::CompileCheck),
    ("qemu_patched_binary", NonCell::Static),
    (
        "qos",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; QoS API",
        ),
    ),
    ("rclrs_talker_port", NonCell::FeatureLane),
    (
        "realtime_subnode_cpp_e2e",
        NonCell::Secondary(
            "Linux/Cpp/Zenoh/RealtimeSchedTasks/Workspace — answered by realtime_sched_tasks_e2e",
        ),
    ),
    (
        "realtime_subnode_cpp_portable_e2e",
        NonCell::Secondary(
            "Linux/Cpp/Zenoh/RealtimeSchedTasks/Workspace — answered by realtime_sched_tasks_e2e",
        ),
    ),
    ("readiness_park", NonCell::FeatureLane),
    ("repo_root_is_unified", NonCell::Static),
    (
        "rmw_coordinate_truth",
        NonCell::Secondary(
            "boots every workspace row to check node registration on the right RMW — registration, not delivery, so it answers no cell",
        ),
    ),
    ("ros_editions_bridge", NonCell::Edition),
    ("ros_editions_codegen", NonCell::Edition),
    ("ros_editions_e2e", NonCell::Edition),
    ("ros_editions_nano_interop", NonCell::Edition),
    ("ros_editions_smoke", NonCell::Edition),
    (
        "rt_sched_levels_e2e",
        NonCell::Secondary(
            "Linux/Cpp/Zenoh/RealtimeSchedTasks/Workspace — answered by realtime_sched_tasks_e2e; this one \
             asserts preemption order, a kernel budget throttle and RFC-0002 S1 under \
             SCHED_FIFO/SCHED_DEADLINE, on an rt-sched lane only (phase-162)",
        ),
    ),
    // GitHub #6662 -- the levels every built image wrote, through `nros rt`.
    ("rt_views_every_image", NonCell::CompileCheck),
    (
        "sched_dims_applied_e2e",
        NonCell::Secondary(
            "the matrix::SCHED_CELLS consumer (RFC-0051 §6a); its RealtimeSchedTasks cells are answered by realtime_sched_tasks_e2e",
        ),
    ),
    ("sched_dims_model_coverage", NonCell::Static),
    ("schema_serializer_round_trip", NonCell::Static),
    ("serialized_size_bound", NonCell::Static),
    (
        "service_roundtrip_inprocess_e2e",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Service/Workspace — answered by roundtrip_xprocess_e2e; in-process variant",
        ),
    ),
    (
        "services",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Service/Example — answered by linux_example_reqresp_e2e",
        ),
    ),
    ("signal_fd_wake", NonCell::FeatureLane),
    ("sim_time_clock_e2e", NonCell::Probe("sim-time `/clock`")),
    (
        "stack_overflow_guard",
        NonCell::Probe("a thread that overflows its stack is a fatal error naming the thread"),
    ),
    ("static_memory_declared_pools", NonCell::CompileCheck),
    ("staticlib_duplicate_symbols", NonCell::CompileCheck),
    ("subnode_freestanding_link", NonCell::CompileCheck),
    ("subscription_backlog", NonCell::FeatureLane),
    (
        "subscription_burst_programs",
        NonCell::Probe(
            "a compiled C and C++ subscription gets four messages without a park between",
        ),
    ),
    ("system_toml_sched_tasks_parse", NonCell::Static),
    ("sched_task_filter", NonCell::FeatureLane),
    ("sched_task_wake_fanout", NonCell::FeatureLane),
    // Issue 3017 -- a bare ThreadX kernel probe, no nano-ros runtime.
    (
        "threadx_linux_tick",
        NonCell::Probe("the threadx-linux port's tick keeps host time"),
    ),
    ("time_to_ros_msg", NonCell::Static),
    // #6576 -- a bench image under QEMU, asserting it measures nothing there.
    (
        "timing_suite",
        NonCell::Probe(
            "the timing suite under an emulator reports a dead cycle counter and the profile writer refuses the run; a bench, not a delivery cell",
        ),
    ),
    // GitHub #7073 -- one image's streamed callback trace, decoded.
    (
        "trace_capture_e2e",
        NonCell::Probe(
            "the callback trace a `trace.callbacks` image streams out (a host file on FreeRTOS on POSIX, semihosting on MPS3-AN536) or the host reads out of QEMU guest memory, decoded to its record sequence and its stated loss",
        ),
    ),
    (
        "trigger_conditions",
        NonCell::Probe("in-process guard and trigger conditions, no RMW"),
    ),
    ("wake_latency", NonCell::FeatureLane),
    ("weak_symbol_audit", NonCell::Static),
    ("west_hand_written_entry", NonCell::CompileCheck),
    ("workspace_dirwalk_discovery", NonCell::Static),
    ("workspace_lints_check", NonCell::Static),
    (
        "workspace_metadata",
        NonCell::Secondary(
            "Linux workspace EntryPubsub prebuilt/census checks — the Rust delivery is answered by deployed_native_system_e2e",
        ),
    ),
    ("workspace_shadowing", NonCell::CompileCheck),
    (
        "xrce",
        NonCell::Secondary(
            "Linux/Rust/Xrce/Pubsub/Example (serial too) — answered by linux_example_pubsub_e2e",
        ),
    ),
    ("xrce_concurrent_entities", NonCell::FeatureLane),
    ("xrce_entity_wake", NonCell::FeatureLane),
    ("xrce_guard_wake", NonCell::FeatureLane),
    // Issue 2108 — XRCE's client-side deadline events, a FeatureLane target of
    // `xrce-wake-test` beside the two above.
    ("xrce_deadline", NonCell::FeatureLane),
    ("zenoh_archive_symbols", NonCell::CompileCheck),
    ("zenoh_header_parity", NonCell::CompileCheck),
    (
        "zenoh_send_stall",
        NonCell::Probe(
            "the zenoh link-write stall bound: a router that stops reading ends the session with a visible close (issue 2389), through a proxy over the stress-zenoh bench image",
        ),
    ),
    (
        "zenoh_single_thread",
        NonCell::Probe(
            "the single-threaded zenoh session's link reads: a 64-byte flood floor above the old read-cadence cap, and round trips back near a millisecond after a lease-outlasting callback forces a reconnect (GitHub #6605/#6567), over the single-threaded stress-zenoh bench image",
        ),
    ),
    ("zephyr_leaf_staleness", NonCell::Static),
    ("zephyr_link_layout", NonCell::CompileCheck),
    // Reads the built nucleo_serial west image's RAM against its linker map;
    // boots nothing.
    ("zephyr_nucleo_ram_budget", NonCell::CompileCheck),
    ("zephyr_prjconf_requirements", NonCell::Static),
    ("zephyr_self_pkg", NonCell::CompileCheck),
    // Issue 2897 -- asserts the stack-floor `report.json` of a west fixture by ID.
    ("zephyr_stack_floor_aarch64", NonCell::CompileCheck),
    (
        "zero_copy",
        NonCell::Secondary(
            "Linux/Rust/Zenoh/Pubsub/Example — answered by linux_example_pubsub_e2e; zero-copy receive",
        ),
    ),
    ("zpico_build_matrix", NonCell::CompileCheck),
];

/// Which consumer answers this cell. THE assignment — disjoint by construction
/// (the first matching arm wins, and the arms are ordered so none shadows a
/// narrower one). Total over Runtime cells; `None` only for a BuildOnly or
/// CarveOut cell nobody runs.
pub fn consumer_of(cell: &Cell) -> Option<Consumer> {
    use Consumer::*;
    use Kind as K;
    use Lang as L;
    use PlatformId as P;
    use Rmw as R;
    use Workload as W;
    // A CONFIGURED cell is answered by the test of its configuration
    // (RFC-0051 §7a): its default-build sibling's consumer runs the default
    // build, which is exactly what the configuration is not.
    if !cell.config.is_empty() {
        return match (cell.platform, cell.config) {
            (P::Linux, [Config::Lending, Config::Multisession]) => Some(LoanE2e),
            (P::FreertosMps2, [Config::Lending]) => Some(LendingFreertos),
            (P::QemuBaremetal, [Config::Serial] | [Config::Rtic]) => Some(Emulator),
            (P::Linux, [Config::PeerMode]) => Some(Nano2nano),
            (P::ZephyrNativeSim, [Config::Ctf]) => Some(ZephyrCtfMarkers),
            (
                P::ZephyrNativeSim,
                [Config::ClockHlc]
                | [Config::ClockSntp]
                | [Config::ClockSntpResync]
                | [Config::ClockSntpOnce]
                | [Config::ClockHalt],
            ) => Some(ZephyrClockResolve),
            (P::Linux, [Config::ClockBoard]) => Some(LinuxBoardClock),
            (P::FreertosMps2, [Config::ClockBoard]) => Some(FreertosAn536BoardClock),
            // GitHub #6820 -- the negative control runs in its positive's test.
            (P::FreertosMps2, [Config::MeasureWholeTail]) => Some(FreertosPassTailHandoff),
            _ => None,
        };
    }
    match (cell.platform, cell.lang, cell.rmw, cell.workload, cell.kind) {
        // phase-511 B2 — ahead of the RealtimeSchedTasks arm, whose consumer
        // derives its cases and runs only Runtime cells.
        (P::Fvp, L::Cpp, R::Cyclonedds, W::RealtimeSchedTasks, K::Workspace) => Some(FvpRuntimeWs),
        (P::Fvp, L::C, R::Cyclonedds, W::BoardImport, K::Example) => Some(FvpSmoke),
        // ── the phase-329 W1 consumers, which derive their cases ──────────
        (_, _, _, W::Multihost, _) => Some(Multihost),
        (_, _, _, W::RealtimeSchedTasks, _) => Some(RealtimeSchedTasks),
        (_, _, _, W::Service | W::Action, K::Workspace) => Some(Roundtrip),
        // entry_e2e — the RTOS EntryPubsub subset it boots. ZENOH only: its
        // exec table is keyed without the RMW, so a Cyclone cell here booted
        // the zenoh image (phase-510 W3 found it on Zephyr C++).
        (P::ThreadxLinux, L::C | L::Cpp | L::Mixed, R::Zenoh, W::EntryPubsub, _) => Some(Entry),
        (P::ThreadxRiscv64, L::C, R::Zenoh, W::EntryPubsub, _) => Some(Entry),
        (P::FreertosMps2, L::C | L::Cpp | L::Mixed, R::Zenoh, W::EntryPubsub, _) => Some(Entry),
        (P::ZephyrNativeSim, L::C | L::Cpp | L::Mixed, R::Zenoh, W::EntryPubsub, _) => Some(Entry),
        (P::NuttxArm, L::C | L::Rust, R::Zenoh, W::EntryPubsub, _) => Some(Entry),
        (
            P::ZephyrNativeSim,
            L::Rust,
            _,
            W::Params | W::Qos | W::Lifecycle | W::Safety,
            K::Workspace,
        ) => Some(Entry),
        (P::ZephyrNativeSim, L::Cpp, _, W::Params, K::Workspace) => Some(Entry),
        (
            P::Linux,
            _,
            _,
            W::CustomMsg
            | W::Logging
            | W::Qos
            | W::Lifecycle
            | W::Safety
            | W::Remap
            | W::BeforeBoot,
            K::Workspace,
        ) => Some(WorkspaceFeatures),
        // ── consumers that hand-list their cases (`assert_consumer_cases`) ─
        // phase-511 A1–A6. Ahead of the wider arms below that would otherwise
        // take them: `(_, Params, Example) => ParamStoreCarve` and the
        // `(QemuBaremetal, _, Example) => Emulator` catch-all.
        (P::Linux, L::C | L::Cpp, R::Zenoh, W::Params, K::Example) => Some(ParametersRoundtrip),
        // Issue 2304 — the C example's Cyclone twin.
        (P::Linux, L::C, R::Cyclonedds, W::Params, K::Example) => Some(ParametersRoundtrip),
        (P::Linux, L::Rust, R::Zenoh, W::Qos, K::Example) => Some(QosOverrides),
        (P::Linux, L::Rust, R::Zenoh, W::CustomMsg, K::Example) => Some(CustomMsg),
        (P::Linux, _, R::Zenoh, W::Safety, K::Example) => Some(Safety),
        (_, L::Rust, R::Zenoh, W::Logging, K::Example) => Some(LoggingSmoke),
        (P::QemuBaremetal, L::Rust, R::Zenoh, W::BoardEntryBoot, K::Example) => {
            Some(BaremetalRunPlan)
        }
        // phase-511 B1, B3.
        (P::FreertosMps2, L::Cpp, R::Cyclonedds, W::EntryPubsub, K::Workspace) => {
            Some(FreertosQemu)
        }
        // Issue #6315 — the mps3-an536 Rust pair, on a free FreeRTOS coordinate
        // because the board has no axis of its own (issue #6439).
        (P::FreertosMps2, L::Rust, R::Zenoh, W::Pubsub, K::Workspace) => Some(FreertosQemu),
        (P::Px4, L::Rust, R::Xrce, W::Pubsub, K::Example) => Some(Px4Xrce),
        (P::Px4, L::Cpp, R::Uorb, W::Pubsub, K::Example) => Some(Px4Sitl),
        // GitHub #7695.
        (P::Linux, L::Rust, R::Local, W::Pubsub, K::Example) => Some(LocalRmwImage),
        (P::Linux, _, _, W::Pubsub, K::Example) => Some(LinuxExamplePubsub),
        (P::Linux, _, _, W::Service | W::Action, K::Example) => Some(LinuxExampleReqresp),
        (P::Linux, _, _, W::ExecutorBoundNode, K::Example) => Some(LinuxExampleExecutorBoundNode),
        (P::Linux, _, _, W::CustomLink, K::Example) => Some(LinuxExampleCustomLink),
        (P::Linux, L::Rust, R::Zenoh, W::ChainMerges, K::Workspace) => Some(ChainMerges),
        (_, _, _, W::Port | W::PortSmoke | W::PortMonitor | W::PortWorkspace, K::Example) => {
            Some(PortTemplates)
        }
        (P::ZephyrQemuCortexM, _, _, W::Pubsub | W::BootReport | W::IdleWake, K::Example) => {
            Some(ZephyrCortexM)
        }
        // Issue 2780.
        (P::ZephyrQemuCortexM, L::C, R::Xrce, W::Lifecycle, K::Workspace) => Some(ZephyrCortexM),
        // Issue 2428.
        (P::FreertosMps2, L::C | L::Cpp | L::Rust, R::Zenoh, W::Lifecycle, K::Workspace) => {
            Some(FreertosLifecycle)
        }
        // phase-544 W2 (issue 2273).
        (_, _, _, W::ViolationChannel, _) => Some(ViolationChannel),
        // GitHub #6820.
        (P::FreertosMps2, L::Rust, R::Zenoh, W::PassTailHandoff, K::Workspace) => {
            Some(FreertosPassTailHandoff)
        }
        // GitHub #7437.
        (P::FreertosMps2, L::Rust, R::Zenoh, W::AsyncServiceClient, K::Workspace) => {
            Some(FreertosAsyncServiceClient)
        }
        // issue 2389.
        (P::ZephyrNativeSim, L::Rust, R::Zenoh, W::ConnectBudget, K::Example) => {
            Some(ZephyrConnectBudget)
        }
        (P::ZephyrNucleoF767zi, L::C, R::Zenoh, W::Pubsub, K::Example) => Some(ZephyrRenodeTwin),
        (P::ZephyrNativeSim, _, _, W::Pubsub | W::Service | W::Action, K::Example) => Some(Zephyr),
        (P::ZephyrNativeSim, L::Rust, R::Zenoh, W::EntryPubsub, K::Workspace) => Some(Zephyr),
        (
            P::FreertosMps2 | P::NuttxArm | P::ThreadxLinux | P::ThreadxRiscv64,
            _,
            R::Zenoh,
            W::Pubsub | W::Service | W::Action,
            K::Example,
        ) => Some(RtosE2e),
        (_, _, _, W::TypedCarrier, K::Example) => Some(TypedCarrier),
        (_, _, _, W::Params, K::Example) => Some(ParamStoreCarve),
        (P::ThreadxLinux, _, R::Cyclonedds, _, K::Example) => Some(LinuxApi),
        (P::ThreadxRiscv64, _, _, W::Errno, K::Example) => Some(ThreadxRiscv64Qemu),
        (P::ThreadxRiscv64, _, R::Cyclonedds, W::Pubsub, K::Example) => Some(ThreadxRiscv64Qemu),
        (P::NuttxRiscv, _, _, W::Pubsub, K::Example) => Some(CRiscvNuttx),
        (P::QemuBaremetal, _, _, _, K::Example) => Some(Emulator),
        (P::Linux, L::Rust, R::Zenoh, W::EntryPubsub, K::Workspace) => Some(DeployedNativeSystem),
        (P::FreertosMps2, L::Rust, R::Zenoh, W::EntryPubsub, K::Workspace) => Some(BridgeNetwork),
        (P::FreertosPosix, _, _, W::EntryPubsub, K::Workspace) => Some(FreertosPosix),
        (P::Linux, L::C | L::Cpp, _, W::Params, K::Workspace) => Some(CppCParamLiveRead),
        (P::Linux, L::Rust, _, W::Params, K::Workspace) => Some(ParamLiveRead),
        // GitHub #7388.
        (P::Linux, L::Cpp, R::Zenoh, W::AdvertisedState, K::Workspace) => {
            Some(CppPublisherGraphGid)
        }
        _ => None,
    }
}

/// One cell's coordinate, as a consumer declares the cases it runs.
pub type CellCoord = (PlatformId, Lang, Rmw, Workload, Kind);

fn cell_key(coord: CellCoord, config: &[Config]) -> String {
    if config.is_empty() {
        format!("{coord:?}")
    } else {
        format!("{coord:?} +{config:?}")
    }
}

/// The Runtime cells [`consumer_of`] assigns to `consumer`, as coordinates
/// (with the configuration set, for a configured cell).
pub fn consumer_cells(consumer: Consumer) -> std::collections::BTreeSet<String> {
    answered_cells()
        .filter(|c| consumer_of(c) == Some(consumer))
        .map(|c| cell_key((c.platform, c.lang, c.rmw, c.workload, c.kind), c.config))
        .collect()
}

/// The binding a hand-listing consumer carries (RFC-0051 §7c): the cases it
/// runs are exactly the Runtime cells assigned to it. A case with no cell
/// runs a coordinate the matrix does not model; a cell with no case is a
/// Runtime cell nobody runs. Both are reds here, with the coordinate named.
pub fn assert_consumer_cases(consumer: Consumer, covered: &[CellCoord]) {
    let configured: Vec<(CellCoord, &'static [Config])> =
        covered.iter().map(|c| (*c, &[][..])).collect();
    assert_consumer_config_cases(consumer, &configured);
}

/// [`assert_consumer_cases`] for a consumer that runs CONFIGURED cells: each
/// case names its configuration set too (RFC-0051 §7a).
pub fn assert_consumer_config_cases(
    consumer: Consumer,
    covered: &[(CellCoord, &'static [Config])],
) {
    let declared: std::collections::BTreeSet<String> =
        covered.iter().map(|(c, k)| cell_key(*c, k)).collect();
    let assigned = consumer_cells(consumer);
    let unrun: Vec<_> = assigned.difference(&declared).collect();
    let unmodeled: Vec<_> = declared.difference(&assigned).collect();
    assert!(
        unrun.is_empty() && unmodeled.is_empty(),
        "`tests/{}.rs` ({consumer:?}) is out of step with matrix::CELLS:\n  \
         Runtime cells assigned to it that it does not run: {unrun:?}\n  \
         cases it runs that no Runtime cell assigned to it models: {unmodeled:?}\n\
         Fix the case list, the cell's tier, or `consumer_of` (RFC-0051 §7c).",
        consumer.binary()
    );
}

// =============================================================================
// Realtime-dim matrix (RFC-0051 §6a, phase-329 W2)
// =============================================================================

/// The scheduler knob whose HONORING (or honest fallback) a sched-dim cell
/// asserts at boot. Each is a real-time sched task attribute the `ws-realtime`
/// fixtures declare in `system_model.yaml`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SchedDim {
    /// `core_id` pin → `k_thread_cpu_pin` / `pthread_setaffinity` / … .
    CorePin,
    /// `deadline_us` → `k_thread_deadline_set` (Zephyr EDF).
    EdfDeadline,
    /// `preempt_threshold` → ThreadX `tx_thread_preemption_change`.
    PreemptThreshold,
    /// `time_slice_us` → ThreadX `tx_thread_time_slice_change`.
    TimeSlice,
    /// `budget_us`/`period_us` → NuttX `SCHED_SPORADIC`.
    SporadicBudget,
    /// sched task priority → NuttX per-sched-task `SCHED_FIFO` priority.
    SchedTaskPriority,
    /// issue 0260 — `core` verified as PLACEMENT on a MULTI-CORE image: the
    /// sched task is observed running on the cpu it declared.
    ///
    /// Distinct from [`SchedDim::CorePin`], which verifies that the kernel
    /// ACCEPTED the pin. On a uniprocessor image acceptance is true and says
    /// nothing — cpu 0 is the only cpu the tier could be on — so the two dims
    /// assert genuinely different claims and both are worth keeping.
    CorePinPlacement,
    /// issue 1537 — a DERIVED sched task priority lands BELOW the image's own
    /// transport band: the Zephyr boot report
    /// (`nros_zephyr_report_sched_task_vs_transport`) stays silent on an image whose
    /// band differs from the Kconfig defaults projection.
    ///
    /// Distinct from [`SchedDim::SchedTaskPriority`], which asserts an AUTHORED
    /// priority is adopted. Here nothing is authored: `nros::main!` derives the
    /// table, and the claim is about WHERE it allocated — out of the image's
    /// `.config`, or out of the projection. Only a lowered-band image can tell
    /// those apart; on a default-band image they are the same numbers.
    DerivedSchedTaskBelowTransport,
}

/// One realtime-dim matrix cell: a `(dim × platform × lang)` coordinate. Like
/// [`Cell`] this is NEUTRAL — the boot mechanism, markers, and assert shape are
/// the consumer's execution data (`tests/sched_dims_applied_e2e.rs`), not table
/// facts. Every cell boots a `ws-realtime-*` fixture (shared with
/// `realtime_sched_tasks_e2e`).
#[derive(Copy, Clone, Debug)]
pub struct SchedCell {
    pub dim: SchedDim,
    pub platform: PlatformId,
    pub lang: Lang,
    pub tier: Tier,
}

const fn sched(dim: SchedDim, platform: PlatformId, lang: Lang, tier: Tier) -> SchedCell {
    SchedCell {
        dim,
        platform,
        lang,
        tier,
    }
}

/// The realtime-dim matrix (phase-329 W2 — replaces the 10 hand-written
/// `*_applied.rs` files, one `#[test]` each). Every dim a `ws-realtime` fixture
/// declares has a cell here; the consumer iterates them.
pub const SCHED_CELLS: &[SchedCell] = {
    use Lang::*;
    use PlatformId::*;
    use SchedDim::*;
    use Tier::Runtime;
    &[
        // core-pin — one per platform family that can pin (RFC-0052 fail-loud).
        sched(CorePin, ZephyrNativeSim, Rust, Runtime),
        sched(CorePin, NuttxArm, Rust, Runtime),
        sched(CorePin, ThreadxLinux, Rust, Runtime),
        sched(CorePin, FreertosMps2, Cpp, Runtime),
        sched(CorePin, Linux, Rust, Runtime),
        // issue 0260 — the ONLY multi-core cell: `core = 1` observed, not just
        // accepted. Zephyr/C on `qemu_cortex_a53/.../smp`.
        sched(CorePinPlacement, ZephyrNativeSim, C, Runtime),
        // Zephyr EDF deadline — all three language arms (W5.5 + W5.8).
        sched(EdfDeadline, ZephyrNativeSim, Rust, Runtime),
        sched(EdfDeadline, ZephyrNativeSim, Cpp, Runtime),
        sched(EdfDeadline, ZephyrNativeSim, C, Runtime),
        // NuttX sporadic + sched-task-priority.
        sched(SporadicBudget, NuttxArm, Cpp, Runtime),
        sched(SchedTaskPriority, NuttxArm, Rust, Runtime),
        // issue 0636 — the C/C++ arm of the same board. `nuttx_run_sched_tasks.c`
        // took `&tiers[0]` as its session owner long after the Rust arm stopped,
        // and nothing noticed because no cell asserted tier priority on this
        // arm at all: the C arm applied priorities at `pthread_create` time and
        // printed nothing, so #579's "every declaring tier prints its marker"
        // was enforced in one language only. Both arms now route through
        // `nros_nuttx_apply_current_priority`, one implementation and one
        // marker, and this cell is what keeps them from diverging again.
        sched(SchedTaskPriority, NuttxArm, Cpp, Runtime),
        // issue 0636 — the FreeRTOS arm of the same rule. Added with the seam
        // that made it assertable: this kernel printed no sched-task-priority marker
        // in either language, so #579 was enforced on NuttX alone and a boot
        // task adopting NO priority at all had no cell that could see it. Both
        // languages, because one seam TU serves both entries.
        sched(SchedTaskPriority, FreertosMps2, Cpp, Runtime),
        sched(SchedTaskPriority, FreertosMps2, C, Runtime),
        // issue 1537 — the ONLY Rust Zephyr image whose tiers `nros::main!`
        // DERIVES (`realtime-rust/src/derived_bringup`), on an image with a
        // lowered transport band. A macro that regressed to the Kconfig
        // defaults projection puts both sched tasks inside that band and the boot
        // report fires; measured, not reasoned.
        sched(
            DerivedSchedTaskBelowTransport,
            ZephyrNativeSim,
            Rust,
            Runtime,
        ),
        // ThreadX preempt-threshold + time-slice.
        sched(PreemptThreshold, ThreadxLinux, Rust, Runtime),
        sched(TimeSlice, ThreadxLinux, Rust, Runtime),
    ]
};

/// Runtime sched-dim cells — what the consumer iterates.
pub fn sched_runtime_cells() -> impl Iterator<Item = &'static SchedCell> {
    SCHED_CELLS
        .iter()
        .filter(|c| matches!(c.tier, Tier::Runtime))
}

/// Issue 2997 -- the test binaries a `just <module> test` run must select:
/// for each module, the [`consumer_of`] every Runtime cell of its platforms,
/// so a platform lane runs every cell the matrix says it owns, never a hand
/// list. Hand lists ran 3 of NuttxArm's 6 consumers, 1 of ThreadxLinux's 5
/// and none of QemuBaremetal's. Linux (its scope runs `test-all`) and an
/// own-lane platform (`Px4`) are not module runs.
///
/// Committed as [`MODULE_CONSUMERS_FILE`], which the recipes read; the test
/// `module_consumers_file_is_current` holds it to this.
#[must_use]
pub fn module_consumers()
-> std::collections::BTreeMap<&'static str, std::collections::BTreeSet<&'static str>> {
    let mut out: std::collections::BTreeMap<_, std::collections::BTreeSet<_>> = Default::default();
    for c in CELLS {
        if !matches!(c.tier, Tier::Runtime)
            || c.platform == PlatformId::Linux
            || c.platform.own_lane().is_some()
        {
            continue;
        }
        if let Some(k) = consumer_of(c) {
            out.entry(c.platform.just_module())
                .or_default()
                .insert(k.binary());
        }
    }
    out
}

/// Where [`module_consumers`] is committed, relative to this crate.
pub const MODULE_CONSUMERS_FILE: &str = "module-consumers.txt";

/// [`module_consumers`] as the committed file's text: one `<module> <binary>`
/// line each, sorted, under a header naming how to regenerate it.
#[must_use]
pub fn module_consumers_text() -> String {
    let mut s = String::from(
        "# GENERATED from matrix::module_consumers (consumer_of over matrix::CELLS) -- do not edit.\n\
         # Regenerate: NROS_WRITE_MODULE_CONSUMERS=1 cargo test -p nros-tests --lib module_consumers_file_is_current\n\
         # Read by scripts/test/module-consumers.sh for each `just <module> test` (issue 2997).\n",
    );
    for (module, bins) in module_consumers() {
        for b in bins {
            s.push_str(&format!("{module} {b}\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    /// phase-329 W1 gate G5 — the consumer-claim partition is sound.
    ///
    /// (1) Every Runtime cell of a FULLY-OWNED workload (`Multihost`,
    /// `RealtimeSchedTasks`, workspace `Service`/`Action`) is claimed by a W1
    /// consumer — so adding such a cell to `CELLS` can never leave it un-run
    /// (the "adding a row adds no test" defect). (2) Every consumer still claims
    /// at least one Runtime cell — a tripwire against a workload/platform set
    /// silently vanishing from `CELLS`. Exec-arm totality over each claim is
    /// enforced at runtime (a claimed cell with no `exec_for` arm panics loudly
    /// in the consumer), since exec tables live in the per-test binaries.
    #[test]
    fn every_runtime_cell_has_a_consumer() {
        // RFC-0051 §7c — `consumer_of` is TOTAL over Runtime and Gated cells.
        let unowned: Vec<_> = answered_cells()
            .filter(|c| consumer_of(c).is_none())
            .collect();
        assert!(
            unowned.is_empty(),
            "Runtime cell(s) no consumer answers — give each a `consumer_of` arm and a \
             test that runs it, or a tier saying what unlocks it: {unowned:#?}"
        );
        // And every consumer still owns a cell — a tripwire against a
        // consumer file whose workload/platform set vanished, so it runs nothing.
        for &cons in Consumer::ALL {
            assert!(
                answered_cells().any(|c| consumer_of(c) == Some(cons)),
                "consumer {cons:?} (`tests/{}.rs`) claims no Runtime cell",
                cons.binary()
            );
        }
    }

    /// phase-329 W2 — the realtime-dim table is populated and every declared
    /// `SchedDim` variant has at least one cell (a tripwire against a dim's
    /// cells vanishing from the table, the 0380 loss shape at the matrix layer).
    #[test]
    fn sched_dims_table_covers_every_dim() {
        assert!(!SCHED_CELLS.is_empty(), "the realtime-dim matrix is empty");
        for dim in [
            SchedDim::CorePin,
            SchedDim::EdfDeadline,
            SchedDim::PreemptThreshold,
            SchedDim::TimeSlice,
            SchedDim::SporadicBudget,
            SchedDim::SchedTaskPriority,
            SchedDim::CorePinPlacement,
            SchedDim::DerivedSchedTaskBelowTransport,
        ] {
            assert!(
                sched_runtime_cells().any(|c| c.dim == dim),
                "realtime-dim {dim:?} has no Runtime cell — its coverage vanished from SCHED_CELLS"
            );
        }
    }

    /// `Mixed` is a workspace-only axis value.
    #[test]
    fn mixed_lang_only_in_workspace_cells() {
        for c in CELLS {
            if matches!(c.lang, Lang::Mixed) {
                assert!(
                    matches!(c.kind, Kind::Workspace),
                    "Mixed cell outside Workspace: {c:?}"
                );
            }
        }
    }

    /// No duplicate coordinates — each (platform, lang, rmw, workload,
    /// kind) appears at most once.
    #[test]
    fn cells_unique() {
        let mut seen = std::collections::HashSet::new();
        for c in CELLS {
            let key = (
                c.platform.index(),
                c.lang as u8 as u16,
                c.rmw.index(),
                c.workload.port_offset(),
                c.kind as u8,
                // phase-510 — a configured cell shares its default-build
                // sibling's coordinate; the configuration set tells them apart.
                c.config.iter().map(|k| *k as u8).collect::<Vec<_>>(),
            );
            assert!(seen.insert(key), "duplicate cell: {c:?}");
        }
    }

    /// phase-511 B4 — a `Dormant` row is true only while its platform has no
    /// cell a test answers. Reviving one makes the binary that cell's consumer.
    #[test]
    fn dormant_rows_name_a_platform_with_no_answered_cell() {
        for (bin, why) in NON_CELL_TESTS {
            if let NonCell::Dormant(p, reason) = why {
                let live: Vec<_> = answered_cells().filter(|c| c.platform == *p).collect();
                assert!(
                    live.is_empty(),
                    "`tests/{bin}.rs` is NonCell::Dormant({p:?}, {reason:?}), but {p:?} has \
                     answered cells {live:#?}: make the binary their consumer"
                );
            }
        }
    }

    /// Every carve-out / build-only reason is non-empty (audit GL-0029).
    #[test]
    fn gap_sched_tasks_carry_reasons() {
        for c in CELLS {
            match c.tier {
                Tier::BuildOnly(r) | Tier::CarveOut(r) | Tier::Gated(r) => {
                    assert!(!r.is_empty(), "empty reason: {c:?}")
                }
                Tier::Runtime => {}
            }
        }
    }

    // Issue 2997 -- the committed list the recipes read IS the derivation.
    #[test]
    fn module_consumers_file_is_current() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(super::MODULE_CONSUMERS_FILE);
        let want = super::module_consumers_text();
        if std::env::var_os("NROS_WRITE_MODULE_CONSUMERS").is_some() {
            std::fs::write(&path, &want).unwrap();
        }
        let got = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            got == want,
            "{} is stale against matrix::CELLS. Regenerate:\n  \
             NROS_WRITE_MODULE_CONSUMERS=1 cargo test -p nros-tests --lib module_consumers_file_is_current",
            path.display()
        );
        // Each nightly module owns cells, and the board QemuBaremetal's
        // consumers (issue 2997's case) are in it.
        let m = super::module_consumers();
        assert!(
            m.get("qemu").is_some_and(|b| b.contains("emulator")),
            "{m:?}"
        );
        assert!(!m.contains_key("px4") && !m.contains_key("linux"), "{m:?}");
    }
}
