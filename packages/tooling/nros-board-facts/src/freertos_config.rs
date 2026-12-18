//! The FreeRTOS task-scheduling defaults, in one place.
//!
//! `nros_board_freertos::Config::default()`, the MPS2 board's
//! `build.rs::emit_nros_app_config` and `cmake/templates/freertos_app_config.c.in`
//! each carried their own copy of these eight numbers, and they had **already
//! drifted**: `app_stack_bytes` read 393216 in Rust, 262144 in the board's
//! `build.rs` C-string mirror and 524288 in the CMake template. That is exactly
//! the silent-drift class this phase exists to remove, so the numbers live here
//! and the emitters read them.
//!
//! This module is `no_std` and dependency-free so the runtime `Config` and the
//! `build.rs` emitter can share it — the emitter itself is in
//! `nros_board_common::freertos_build`, behind its `build-helpers`.

/// FreeRTOS's `configMAX_PRIORITIES` in the shared `FreeRTOSConfig.h`. Usable
/// task priorities are `0..=FREERTOS_MAX_PRIORITY - 1`; `xTaskCreate` asserts
/// on anything higher.
pub const FREERTOS_MAX_PRIORITY: u32 = 8;

/// THE normalized-0–31 → raw-FreeRTOS priority conversion.
///
/// This is the one place the mapping exists. It used to exist in two, and they
/// did not agree — which is the same silent-drift class as the numbers above,
/// one level up in the abstraction:
///
/// | path | normalized 16 became |
/// | --- | --- |
/// | `Config::to_freertos_priority` (Rust entry) | **4** — proportional |
/// | `clamp_prio` (C entry, `freertos_c_entry.c`) | **7** — saturating |
///
/// So one config produced two different schedules depending on which entry the
/// image used. Worse on the C side: every default was ≥ 8 (`app_priority` 12,
/// zenoh read/lease and poll 16), so all four SATURATED to 7 and the intended
/// ordering — app below transport — collapsed into "everything equal".
///
/// The conversion is proportional rather than saturating because the scale is a
/// *band*, not a range to be clipped: `31` means "most urgent available" on
/// whatever port, and clipping maps most of the band onto one value.
pub const fn to_freertos_priority(normalized: u8) -> u32 {
    let n = if normalized > 31 { 31 } else { normalized };
    // Round-to-nearest over the 0-31 → 0-7 span: (n * 7 / 31), doubled and
    // offset so integer division rounds instead of truncating.
    (n as u32 * (FREERTOS_MAX_PRIORITY - 1) * 2 + 31) / 62
}

/// Priorities are **RAW FreeRTOS** — `0..configMAX_PRIORITIES-1`, higher = more
/// urgent — the same units a `[tasks.<name>.freertos] priority` is written in.
///
/// They were on a normalized 0–31 scale, and that was the defect: a sched task and a
/// transport task both end up at `xTaskCreate` in ONE priority space, so an
/// author comparing `priority = 5` against a transport band that read "16"
/// concluded the sched task was below it when it was above. Two numbers that are
/// compared must be in one unit.
///
/// The normalized band still exists as an INPUT spelling — see
/// [`to_freertos_priority`] and the `[node.rt]` arm of the board's TOML parser
/// — so configs written against the old scale keep working. What no longer
/// exists is a normalized value living in this struct, where the thing reading
/// it cannot tell which scale it is on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FreertosScheduling {
    /// Application task priority (RAW FreeRTOS).
    pub app_priority: u8,
    /// Application task stack size in bytes.
    pub app_stack_bytes: u32,
    /// zenoh-pico read task priority (RAW FreeRTOS). The read task is
    /// zenoh-pico 1.10's executor thread: it also runs the lease and the
    /// keep-alive, so there is no lease task and no lease field.
    pub zenoh_read_priority: u8,
    /// zenoh-pico read (executor) task stack size in bytes.
    pub zenoh_read_stack_bytes: u32,
    /// Network poll task priority (RAW FreeRTOS).
    pub poll_priority: u8,
    /// Network poll interval in milliseconds.
    pub poll_interval_ms: u32,
}

/// The default application task stack, in bytes, when the build sets no
/// override. See [`app_stack_bytes`] for the measurement it comes from.
pub const DEFAULT_APP_STACK_BYTES: u32 = 131072;

impl Default for FreertosScheduling {
    fn default() -> Self {
        Self {
            // Issue 0623 — RAW FreeRTOS now, and these are EXACTLY what the
            // normalized values resolved to, so the schedule is unchanged:
            // `to_freertos_priority(12) == 3`, `(16) == 4`. The historical
            // chain was APP_TASK_PRIORITY=3 -> normalized 12 -> back to 3, and
            // POLL_TASK_PRIORITY=4 -> 16 -> back to 4; the round trip is gone
            // and the constants are the ones that reach `xTaskCreate`.
            //
            // CLAUDE.md's FreeRTOS pitfall entry requires the poll task at
            // >= 4, which is now literally what is written here rather than
            // something a reader has to compute.
            app_priority: 3,
            app_stack_bytes: DEFAULT_APP_STACK_BYTES,
            zenoh_read_priority: 4,
            zenoh_read_stack_bytes: 5120,
            poll_priority: 4,
            poll_interval_ms: 5,
        }
    }
}

/// Resolve the app-task stack size from the `NROS_MEMORY_APP_STACK_BYTES` build
/// override (`memory.app_stack_bytes`, in bytes), in the one spelling both
/// readers share.
///
/// The Rust `Config` passes `option_env!("NROS_MEMORY_APP_STACK_BYTES")`, a
/// `build.rs` passes `env::var(..).ok().as_deref()`. Both land here so the
/// parser cannot drift.
///
/// The default is **128 KiB, and it is MEASURED**. Every FreeRTOS
/// task stack here is drawn from the FreeRTOS heap (heap_4, `ucHeap[]` in
/// `.bss`, sized in `nros-board-freertos/build.rs`), and a spawned sched task whose
/// `stack_bytes` is 0 gets this number too — so it is charged once per task,
/// not once per image.
///
/// What the measurement is: `uxTaskGetStackHighWaterMark` on the app task at
/// the end of the register pass, which is the deepest point bring-up reaches.
/// Eight images on qemu mps2-an385, each run to a live zenoh session:
///
/// | image | after boot bringup | after `Executor::open` | after register |
/// | --- | --- | --- | --- |
/// | rust/talker | 5 040 | 8 952 | 25 160 |
/// | rust/listener | 5 040 | 8 952 | 24 784 |
/// | rust/service-server | 5 040 | 8 952 | 25 936 |
/// | rust/service-client | 5 040 | 8 952 | 26 992 |
/// | rust/action-server | 5 040 | 8 952 | **36 152** |
/// | rust/action-client | 5 040 | 8 952 | 33 584 |
/// | workspaces/rust (2 nodes) | 3 208 | 10 752 | 23 296 |
/// | workspaces/realtime-rust (2 sched tasks) | 3 208 | — | 22 184 boot / 22 368 sched task |
///
/// So the worst in-tree peak is **36 152 bytes** and this default is 3.6x it.
/// Reproduce it from any image's own boot output: `report_stack_peak` in
/// `nros-board-freertos/src/entry.rs` prints the line, so nobody has to patch
/// the board to learn the number again. The table above was taken with a
/// throwaway probe; the shipped line reads 8 bytes HIGHER (36 160 for
/// action-server) because the reporting call has a frame of its own — that
/// delta is the difference between the two, not drift.
///
/// The three claims this replaces were each false, and each had outlived its
/// subject by phases:
///
/// - *"the Rust zenoh executor can exceed 160 KiB opening a FreeRTOS session
///   with lwIP up"* — measured **8 952** bytes at exactly that point, on every
///   one of the eight images. Off by 18x.
/// - *"the older Entry / run-plan Executor open overflows the older
///   256 KiB"* — whatever was seen then, nothing on
///   this path now comes within 7x of 256 KiB.
/// - *"a 10-node macro entry's register pass overflows even 384 KiB, hence the
///   override"* — true, and about an OUT-OF-TREE consumer (the sentinel entry
///   of `a60b80da3`, which ships 896 KiB). It argued for the override, never
///   for the default: an entry that overflows 384 KiB is not served by a
///   384 KiB default either. Nothing in this tree sets the override.
///
/// A bigger entry raises it — `NROS_MEMORY_APP_STACK_BYTES`, or a `[node.rt]
/// app_stack_bytes`. Getting it wrong is loud but MISATTRIBUTED, which is worth
/// knowing before you read the log. The bracketing run, same image, same
/// router:
///
/// - `NROS_MEMORY_APP_STACK_BYTES=40960` → boots, serves goals, and reports
///   `app task stack peak 36160 of 40960 bytes (4800 free)`. The measurement
///   predicts the boundary to within 5 KiB.
/// - `NROS_MEMORY_APP_STACK_BYTES=32768` → `*** MALLOC FAILED ***` and a hang.
///   **NOT** `*** STACK OVERFLOW: <task> ***`, even though the shared
///   `FreeRTOSConfig.h` sets `configCHECK_FOR_STACK_OVERFLOW 2` and the hook is
///   wired: heap_4 hands out the task stack, so the overflow lands in the
///   ADJACENT heap block header and the next `pvPortMalloc` fails before any
///   context switch can check the pattern. The kernel's own stack check cannot
///   win that race here. That was measured before the MPS2-AN385 board had a
///   task stack guard: there the overflow now faults in the
///   guard and the image prints `*** STACK OVERFLOW: <task> ***`. A board
///   without a guard still reports `MALLOC FAILED`.
///
/// So the way to know is the boot line, not the failure.
///
/// # Panics
/// On a non-decimal value — a typo'd stack size must not silently become the
/// default and stack-overflow at runtime.
pub const fn app_stack_bytes(bytes: Option<&str>) -> u32 {
    match bytes {
        Some(s) => parse_decimal(s),
        None => DEFAULT_APP_STACK_BYTES,
    }
}

// =============================================================================
// The FreeRTOS heap default (issue 1197) — DERIVED, from terms that were
// measured on running images, not bisected.
// =============================================================================

/// App-sized task stacks the default heap budgets for.
///
/// Three: the boot task plus two spawned sched tasks. `app_stack_bytes` is charged
/// **per TASK** — a sched task whose `[tasks.*] stack_bytes` is 0 takes the app
/// default too — so a sched-task image multiplies this term rather than sharing it.
/// The deepest in-tree image (`examples/workspaces/realtime-rust`) declares two
/// sched tasks; three is one more than anything shipped, and a deeper image raises
/// `NROS_MEMORY_HEAP_BYTES` with its own `heap peak` line as the evidence.
pub const DEFAULT_HEAP_APP_TASK_SLOTS: usize = 3;

/// Heap an executor costs when it is NOT the one that took the `.bss`
/// reservation — what remains of budgeting executor backing on the heap, and the only backing term left in this
/// budget.
///
/// ONE executor's per-entry storage moved into the named `.bss` static
/// `nros_node::executor::backing::EXECUTOR_BACKING`, so the FIRST executor an
/// image opens costs the heap NOTHING and this budget has no term for it. That
/// is what makes the default independent of a size the board cannot see (issue
/// 1197's whole subject). A SCHED-TASK boot opens one executor per sched task, and
/// `backing::take` is a latch — the second and later ones fell through to
/// `Box::leak` out of this heap. **Neither in-tree sched task road does any more**:
/// the C/C++ runners take the entry's `__nros_sched_task_executor_storage` (issue
/// 1568) and the Rust `run_sched_tasks` the entry's `SchedTaskExecutorBacking` (issue
/// 1571), both `.bss`. What still reaches this term is an older C/C++ entry
/// TU calling the `_ns` runner, an ad-hoc second `Executor::open`, and an
/// entry sized past the reservation — so the term is kept, and the MEASUREMENT
/// below predates both moves (re-measure before lowering it).
///
/// MEASURED: `examples/workspaces/realtime-rust` (2 sched tasks) peaks at **389,064**
/// bytes of heap against **176,920** for the worst single-executor image
/// (`rust/action-client`), both at a 131,072-byte app stack. The difference
/// beyond the second task's stack is **93,216** bytes — a default-sized backing
/// (87,496 by `arm-none-eabi-nm -S` on the wake-latency images, which declare no
/// entities) plus heap_4 block overhead. 131,072 is 1.4x it.
///
/// This is the one term a backing change can re-stale, and it is the one term
/// every image PRINTS a check on: `nros: heap peak <used> of <total>`.
pub const DEFAULT_HEAP_SPARE_EXECUTOR_BYTES: usize = 131_072;

/// Everything in the heap that is neither an app-sized task stack nor a spare
/// executor: the zenoh-pico read + lease task stacks (5,120 each; zenoh-pico
/// 1.10 has the read task only, so this now over-counts by one), the network
/// poll task (1 KiB), the heap-peak reporter (2 KiB), lwIP's tcpip thread and
/// per-socket allocations, and the RMW's per-entity working set.
///
/// MEASURED at **45,848** bytes worst — `rust/action-client`, 176,920 peak less
/// its one 131,072 app stack. The C/C++ carrier agrees to within 1 KiB
/// (`c/action-server` 569,064 less its 524,288 stack = **44,776**), which is the
/// cross-check that this term is a property of the transport and the netstack
/// rather than of a language lane. 65,536 is 1.43x the worse of the two.
pub const DEFAULT_HEAP_WORKING_SET_BYTES: usize = 65_536;

// Issue 2812.
/// What one more PARAMETER-serving node costs heap_4 beyond its
/// six servers' buffer pairs (`nros_sizing_descriptor::service_heap`). The
/// working set above was measured on one-node images, so each further node
/// adds its buffer pairs plus this.
pub const PARAM_NODE_REMAINDER_BYTES: usize = 0;

// Issue 2812.
/// The same for one more LIFECYCLE state machine, beyond its
/// five servers' buffer pairs.
pub const LIFECYCLE_MACHINE_REMAINDER_BYTES: usize = 0;

/// The FreeRTOS heap default for a zenoh image, in BYTES.
///
/// ```text
/// app_stack_bytes * SLOTS + SPARE_EXECUTOR * (SLOTS - 1) + WORKING_SET
/// ```
///
/// At the shipped 131,072-byte app stack that is **720,896** bytes (704 KiB),
/// replacing a bisected 2 MiB literal that predates both of the reductions it
/// was still sized for:
///
/// * `app_stack_bytes` was lowered 393,216 -> 131,072, charged per task;
/// * the first executor's backing moved to `.bss`,
///   so this budget stopped holding it a second time.
///
/// Doing those in two commits is how the subtraction ends up applied twice, and
/// a too-small heap on this port does not say `*** STACK OVERFLOW ***` — heap_4
/// hands out the task stacks, so it says `*** MALLOC FAILED ***` and hangs
/// (that was measured too). Hence one derivation, and hence every image
/// prints its own `nros: heap peak` line so the next person reads the number
/// instead of re-bisecting it.
///
/// VERIFIED by running every in-tree FreeRTOS mps2-an385 image against a live
/// `rmw_zenohd`: the worst peak is `realtime-rust`'s **389,064**, so the default
/// carries 1.85x what the deepest image has ever asked for.
///
/// Not applied to the cyclone / XRCE lane: DDS discovery's working set is a
/// different measurement, and it has its own derivation —
/// [`default_dds_heap_bytes`].
pub const fn default_heap_bytes(app_stack_bytes: u32) -> usize {
    (app_stack_bytes as usize) * DEFAULT_HEAP_APP_TASK_SLOTS
        + DEFAULT_HEAP_SPARE_EXECUTOR_BYTES * (DEFAULT_HEAP_APP_TASK_SLOTS - 1)
        + DEFAULT_HEAP_WORKING_SET_BYTES
}

// =============================================================================
// The DDS heap default (issue 1624) — `FreeRTOSConfig.h`'s
// `NROS_FREERTOS_DDS_HEAP_KB`, which every Cyclone / XRCE image on the CMAKE road
// takes (`cmake/platform/nano-ros-freertos.cmake` selects it by RMW, because
// that road never runs the board build.rs). MEASURED, not inherited.
// =============================================================================

/// Everything in a Cyclone image's heap that is not the app task's stack.
///
/// MEASURED at **382,408** bytes — `workspace-cpp-mps3-an536-freertos` (the
/// C++ `demo_bringup` entry: talker + listener over CycloneDDS, in-image
/// delivery, lwIP on the LAN9118) on qemu `mps3-an536`, 2026-10-02:
/// `nros: heap peak 447944 of 33554432 bytes` less its one 65,536-byte app
/// task stack. That is the SAME entry, CPU (Cortex-R52) and kernel port
/// (`GCC/ARM_CRx_No_GIC`) as `workspace-cpp-s32z270-freertos`, the one in-tree
/// image that compiles this default and cannot boot here. 229,376 of it are
/// the five Cyclone thread stacks the embedded baseline names
/// (`cyclone_config.hpp`: dq.builtins / recv / dq.user at 64 KiB, tev / gc at
/// 16 KiB); the rest is lwIP and the participant's own discovery state.
///
/// 589,824 is 1.54x it — the zenoh term's margin (1.43x) and a little more,
/// because what was NOT measured is a REMOTE participant: the run had none on
/// its LAN, and every remote participant and endpoint adds proxy state that
/// this measurement cannot price. An image in a populated graph reads its own
/// `nros: heap peak` line and raises `NROS_MEMORY_HEAP_BYTES` from it. XRCE has
/// no FreeRTOS image at all; its working set is static pools rather than DDS
/// discovery, so a Cyclone-derived bound over-provisions it rather than under.
pub const DEFAULT_HEAP_DDS_WORKING_SET_BYTES: usize = 589_824;

/// The app-task stack the C/C++ typed carrier gives every FreeRTOS image —
/// `.app_stack_bytes` in `cmake/templates/freertos_app_config.c.in`, where it
/// is measured. Every in-tree non-zenoh FreeRTOS image is C or C++ (the Rust
/// Cyclone fixture is retired, `tests/freertos_qemu.rs`), so this is the stack
/// the non-zenoh default is sized for. A test below reads the template, so the
/// two cannot drift apart.
pub const C_CARRIER_APP_STACK_BYTES: u32 = 65_536;

/// The FreeRTOS heap default for a Cyclone / XRCE image, in BYTES.
///
/// ```text
/// app_stack_bytes + DDS_WORKING_SET
/// ```
///
/// ONE app-sized task, not [`DEFAULT_HEAP_APP_TASK_SLOTS`]: on the C/C++
/// carrier only the app task's stack comes from heap_4 — sched task stacks and
/// TCBs are the entry's statics now — and no sched task executor's
/// backing reaches the heap any more. At the carrier's 65,536-byte
/// stack this is **655,360** bytes (640 KiB), which is what
/// `FreeRTOSConfig.h`'s `NROS_FREERTOS_DDS_HEAP_KB` states; a test below holds
/// the header to it. It replaced a 3 MiB budget nobody had measured. NOT minus
/// the `.bss` sched task stacks: the derivation never contained them.
pub const fn default_dds_heap_bytes(app_stack_bytes: u32) -> usize {
    app_stack_bytes as usize + DEFAULT_HEAP_DDS_WORKING_SET_BYTES
}

/// Const decimal parser for the `NROS_MEMORY_APP_STACK_BYTES` build env.
const fn parse_decimal(s: &str) -> u32 {
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut acc: u32 = 0;
    while i < bytes.len() {
        let d = bytes[i];
        if !d.is_ascii_digit() {
            panic!("NROS_MEMORY_APP_STACK_BYTES must be a decimal byte count");
        }
        acc = acc * 10 + (d - b'0') as u32;
        i += 1;
    }
    acc
}

// phase-581 W5, RFC-0140 D3 N4.
/// `memory.heap_bytes` as the KiB `FreeRTOSConfig.h` takes (`NROS_FREERTOS_HEAP_KB`
/// is that header's C macro, not a knob): the ONE conversion on the cargo road,
/// the twin of `cmake/platform/nano-ros-freertos.cmake`'s on the cmake road.
///
/// # Panics
/// On a size that is not a whole number of KiB: the header cannot hold it, and
/// rounding would build a heap of a size nobody stated.
#[must_use]
pub fn kib_of_heap_bytes(bytes: usize) -> usize {
    if let Some((below, above)) = nearest_whole_kib(bytes) {
        panic!(
            "NROS_MEMORY_HEAP_BYTES={bytes} is not a whole number of KiB: the FreeRTOS heap \
             is configured in KiB, so state a multiple of 1024 (the nearest are {below} or \
             {above}; 0 means none below)"
        );
    }
    bytes / 1024
}

/// The nearest whole-KiB sizes below and above `bytes` (`below` may be 0),
/// or `None` when `bytes` is already whole KiB: what a FreeRTOS size refusal
/// names.
#[must_use]
pub const fn nearest_whole_kib(bytes: usize) -> Option<(usize, usize)> {
    if bytes.is_multiple_of(1024) {
        return None;
    }
    let below = bytes / 1024 * 1024;
    Some((below, below + 1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stack_override_is_read_in_kib() {
        assert_eq!(app_stack_bytes(Some("262144")), 262144);
        assert_eq!(app_stack_bytes(None), DEFAULT_APP_STACK_BYTES);
    }

    #[test]
    fn the_heap_default_tracks_the_app_stack_it_holds() {
        // issue 1197 — the point of the derivation: lower the stack (issue
        // 1146's half) and the heap follows, with no second edit to forget.
        assert_eq!(default_heap_bytes(DEFAULT_APP_STACK_BYTES), 720_896);
        assert_eq!(
            default_heap_bytes(DEFAULT_APP_STACK_BYTES) - default_heap_bytes(65_536),
            (DEFAULT_APP_STACK_BYTES as usize - 65_536) * DEFAULT_HEAP_APP_TASK_SLOTS
        );
    }

    #[test]
    fn the_heap_default_covers_the_worst_measured_image() {
        // `examples/workspaces/realtime-rust` on qemu mps2-an385 against a live
        // `rmw_zenohd`, 2026-09-12: `nros: heap peak 389064 of 2097152 bytes`.
        // A term that shrinks below this is a `*** MALLOC FAILED ***` at boot,
        // which no build-time check can see.
        const WORST_MEASURED_PEAK: usize = 389_064;
        assert!(
            default_heap_bytes(DEFAULT_APP_STACK_BYTES) >= WORST_MEASURED_PEAK,
            "the derived heap default no longer covers the deepest image this \
             tree has measured — re-run the FreeRTOS images and read their \
             `nros: heap peak` lines before moving a term"
        );
    }

    /// Issue 1624 — the measured Cyclone image fits the derived default, with
    /// the margin the term claims.
    #[test]
    fn the_dds_heap_default_covers_the_measured_cyclone_image() {
        // `workspace-cpp-mps3-an536-freertos`, qemu mps3-an536, 2026-10-02.
        const MEASURED_PEAK: usize = 447_944;
        const MEASURED_APP_STACK: usize = 65_536;
        let budget = default_dds_heap_bytes(C_CARRIER_APP_STACK_BYTES);
        assert!(budget >= MEASURED_PEAK);
        const {
            assert!(
                DEFAULT_HEAP_DDS_WORKING_SET_BYTES * 2 >= (MEASURED_PEAK - MEASURED_APP_STACK) * 3,
                "the DDS working-set term no longer carries 1.5x what was measured"
            )
        };
    }

    /// Issue 1624 — `FreeRTOSConfig.h` is a C header and cannot call this
    /// function, so the number is a literal there. This holds the literal to the
    /// derivation, and the carrier's app stack to the constant the derivation
    /// uses: three files, one fact.
    /// Issue 2017 (RFC-0108 D6) -- every FreeRTOS board's FreeRTOSConfig.h
    /// turns time slicing OFF for a level image (`NROS_FREERTOS_LEVEL_IMAGE`,
    /// the per-image input both build roads define) and keeps the kernel
    /// default, ON, for every other image. Read through the host C
    /// preprocessor, so the answer is what a compiler sees, not a text match.
    #[test]
    fn a_level_image_kernel_does_not_time_slice_and_others_keep_the_default() {
        // This crate is `no_std`; the test harness is not.
        extern crate std;
        use std::string::{String, ToString};
        let boards = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../boards");
        let slicing = |header: &std::path::Path, level: bool| -> String {
            let mut cmd = std::process::Command::new("cc");
            cmd.args(["-E", "-dM", "-x", "c"]);
            // Issue 2687 — a board includes the family's config by name, from
            // the directory every FreeRTOS build puts after the board's.
            let root = nros_build_paths::checkout_root_of(&boards).expect("inside a checkout");
            cmd.arg("-I")
                .arg(root.join(nros_build_paths::FREERTOS_FAMILY_CONFIG_DIR));
            if level {
                cmd.arg("-DNROS_FREERTOS_LEVEL_IMAGE=1");
            }
            let out = cmd
                .arg(header)
                .output()
                .unwrap_or_else(|e| panic!("run the host `cc` on {}: {e}", header.display()));
            assert!(
                out.status.success(),
                "{}: {}",
                header.display(),
                String::from_utf8_lossy(&out.stderr)
            );
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .find_map(|l| l.strip_prefix("#define configUSE_TIME_SLICING "))
                .unwrap_or_else(|| panic!("{} defines no configUSE_TIME_SLICING", header.display()))
                .trim()
                .to_string()
        };
        for b in [
            "nros-board-mps2-an385-freertos",
            "nros-board-mps3-an536-freertos",
            "nros-board-s32z270-freertos",
            "nros-board-freertos-posix",
        ] {
            let header = boards.join(b).join("config/FreeRTOSConfig.h");
            assert_eq!(slicing(&header, true), "0", "{b}: a level image slices");
            assert_eq!(
                slicing(&header, false),
                "1",
                "{b}: a non-level image lost the default"
            );
        }
    }

    /// Issue 2623 -- the cmake road's zenoh default is this module's own
    /// zenoh derivation at the C/C++ carrier's app stack, and it still holds
    /// the largest C/C++ zenoh heap peak measured: the tutorial's six-node
    /// project, 251,496 bytes, with the zenoh term's margin.
    #[test]
    fn the_header_states_the_derived_zenoh_default() {
        let header = include_str!(
            "../../../boards/nros-board-freertos/config/nros_freertos_family_config.h"
        );
        let kb: usize = header
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("#define NROS_FREERTOS_ZENOH_HEAP_KB")
                    .map(|rest| rest.trim().parse().expect("a decimal KiB literal"))
            })
            .expect("FreeRTOSConfig.h defines NROS_FREERTOS_ZENOH_HEAP_KB");
        let derived = default_heap_bytes(C_CARRIER_APP_STACK_BYTES);
        assert_eq!(
            kb * 1024,
            derived,
            "FreeRTOSConfig.h's cmake-road zenoh heap default is not the derivation"
        );
        const TUTORIAL_PEAK: usize = 251_496;
        assert!(
            derived * 10 >= TUTORIAL_PEAK * 14,
            "{derived} bytes leave the tutorial's measured peak under 1.4x"
        );
        let cmake = include_str!("../../../../cmake/platform/nano-ros-freertos.cmake");
        assert!(
            cmake.contains("NROS_FREERTOS_HEAP_DEFAULT_ZENOH=1"),
            "nano-ros-freertos.cmake no longer selects the zenoh default"
        );
    }

    #[test]
    fn the_header_states_the_derived_dds_default() {
        let header = include_str!(
            "../../../boards/nros-board-freertos/config/nros_freertos_family_config.h"
        );
        let kb: usize = header
            .lines()
            .find_map(|l| {
                l.trim()
                    .strip_prefix("#define NROS_FREERTOS_DDS_HEAP_KB")
                    .map(|rest| rest.trim().parse().expect("a decimal KiB literal"))
            })
            .expect("FreeRTOSConfig.h defines NROS_FREERTOS_DDS_HEAP_KB");
        assert_eq!(
            kb * 1024,
            default_dds_heap_bytes(C_CARRIER_APP_STACK_BYTES),
            "FreeRTOSConfig.h's non-zenoh heap default is not the derivation"
        );
        // The carrier template takes `.app_stack_bytes` from the configure
        // (`NROS_MEMORY_APP_STACK_BYTES`, phase-518 W4); its default is the
        // first `set(_bytes N)` in `_nros_freertos_entry_app_stack`.
        let template = include_str!("../../../../cmake/templates/freertos_app_config.c.in");
        assert!(
            template.contains(".app_stack_bytes         = @NROS_ENTRY_APP_STACK_BYTES@u"),
            "the carrier template no longer takes .app_stack_bytes from the configure"
        );
        let board_net = include_str!("../../../../cmake/NanoRosBoardNet.cmake");
        let default_bytes: u32 = board_net
            .split("function(_nros_freertos_entry_app_stack")
            .nth(1)
            .and_then(|body| {
                body.lines().find_map(|l| {
                    l.trim()
                        .strip_prefix("set(_bytes ")
                        .and_then(|r| r.strip_suffix(')'))
                })
            })
            .expect("_nros_freertos_entry_app_stack states its default bytes")
            .parse()
            .expect("a decimal byte count");
        assert_eq!(
            default_bytes, C_CARRIER_APP_STACK_BYTES,
            "the C/C++ carrier's app stack moved; the DDS heap default must follow it"
        );
    }

    #[test]
    fn a_size_that_is_not_whole_kib_names_the_nearest_valid_ones() {
        assert_eq!(nearest_whole_kib(65536), None);
        assert_eq!(nearest_whole_kib(65_000), Some((64512, 65536)));
        assert_eq!(nearest_whole_kib(100), Some((0, 1024)));
        assert_eq!(kib_of_heap_bytes(65536), 64);
    }

    #[test]
    #[should_panic(expected = "the nearest are 64512 or 65536")]
    fn a_heap_that_is_not_whole_kib_is_refused_naming_the_nearest() {
        let _ = kib_of_heap_bytes(65_000);
    }

    #[test]
    fn the_poll_task_outranks_the_app_task() {
        // CLAUDE.md's FreeRTOS pitfall: a poll task that does not outrank the
        // app task starves, and lwIP never drains the LAN9118 RX FIFO.
        let sched = FreertosScheduling::default();
        assert!(sched.poll_priority > sched.app_priority);
    }

    /// `cmake/NanoRosRtosServiceHeap.cmake` prices the cmake road with these
    /// remainders; issue 2812.
    #[test]
    #[cfg(feature = "std")]
    fn the_cmake_road_states_these_remainders() {
        let cmake = include_str!("../../../../cmake/NanoRosRtosServiceHeap.cmake");
        let cmake_set = |name: &str| -> usize {
            crate::service_heap::cmake_cache_value(cmake, name)
                .unwrap_or_else(|| panic!("NanoRosRtosServiceHeap.cmake sets no `{name}`"))
        };
        assert_eq!(
            cmake_set("NROS_FREERTOS_PARAM_NODE_REMAINDER"),
            PARAM_NODE_REMAINDER_BYTES
        );
        assert_eq!(
            cmake_set("NROS_FREERTOS_LIFECYCLE_MACHINE_REMAINDER"),
            LIFECYCLE_MACHINE_REMAINDER_BYTES
        );
    }
}
