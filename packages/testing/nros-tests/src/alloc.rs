//! RFC-0051 / phase-295 W1+W4 — the ONE isolation allocator.
//!
//! Every baked-isolation cell of [`crate::matrix::CELLS`] gets a
//! deterministic, matrix-unique (router port, XRCE agent port, ROS domain)
//! assignment from the formulas here — shared by the FIXTURE BAKER (the
//! locator/domain a cell's image compiles in) and the TEST RUNNER (the
//! router/agent the test starts), so the two can never disagree by hand
//! (the pre-295 failure mode: 27 test files hand-mirroring `175xx`
//! fixtures.toml literals).
//!
//! Since the phase-295 W4 re-bake, the formula's numbers ARE the baked
//! numbers everywhere. The zephyr west lane READS them: it asks the
//! `cell-isolation` bin ([`isolation_table`]) instead of recomputing them,
//! and a west row that states its own values is checked against it at emit
//! time (issue 2251). Elsewhere they are still spelled by hand — the
//! `examples/fixtures.toml` locator/domain columns, the threadx cyclone
//! domain bakes (`just/threadx-*.just`) — and
//! [`crate::fixtures::baked_locator`] verifies the locator rows it names.
//! Changing a formula here re-bakes the world — rebuild every affected
//! fixture family after editing.
//!
//! Band layout: `7000 + platform.index() * 400` gives each platform a
//! 400-wide TCP window; within it `workload.port_offset()` (0..=92) +
//! `lang.port_index() * 100` (0/100/200/300) stay < 400 by construction.
//! XRCE agents mirror the same offsets in their own `2000+` band. ROS
//! (DDS) domains get 21 ids per platform (7 workload slots × 3 langs)
//! inside the DDS-valid 1..=232 range. Injectivity is PROVEN by the
//! exhaustive test below over the whole matrix, so extending an axis can
//! never silently collide.
//!
//! Native cells DON'T use this: host processes take runtime-ephemeral
//! ports (`zenohd_router::start_unique`, `xrce_agent::start_unique`) and
//! `unique_ros_domain_id()` — already parallel-safe, strictly better than
//! any static assignment.

use crate::matrix::{Cell, Config, Lang, PlatformId, Rmw, Workload};

/// Base of a platform's 400-wide zenoh/TCP router-port window.
pub const fn platform_port_base(platform: PlatformId) -> u16 {
    7000 + platform.index() * 400
}

/// Base of a platform's XRCE agent UDP-port window (mirrors the TCP
/// window layout in its own 2000+ band).
pub const fn platform_xrce_base(platform: PlatformId) -> u16 {
    2000 + platform.index() * 400
}

/// Zenoh router (or generic TCP locator) port for a baked
/// (platform, lang, workload) coordinate. `kind`/`rmw` don't participate:
/// an Example and a Workspace lane never share a workload coordinate on
/// the same platform (asserted by the injectivity test), and same-cell
/// zenoh/cyclone siblings may share the slot (cyclone never dials it).
pub const fn port_of(platform: PlatformId, lang: Lang, workload: Workload) -> u16 {
    platform_port_base(platform) + workload.port_offset() + lang.port_index() * 100
}

/// [`port_of`] over a matrix cell.
pub const fn port(cell: &Cell) -> u16 {
    port_of(cell.platform, cell.lang, cell.workload)
}

/// The router port an image of this coordinate under `config` dials: the
/// formula [`port_of`], except where the configuration takes an aux slot
/// because its default-build sibling already holds the formula port.
/// `None` when the configuration dials no router port: a `Serial` image's
/// locator names a UART, and its router (or Agent) is the far end of a PTY
/// pair the test creates (phase-535 W6).
pub fn configured_port_of(
    platform: PlatformId,
    lang: Lang,
    workload: Workload,
    config: &[Config],
) -> Option<u16> {
    if config.contains(&Config::Serial) {
        return None;
    }
    if platform == PlatformId::QemuBaremetal
        && lang == Lang::Rust
        && workload == Workload::Pubsub
        && config == [Config::Rtic]
    {
        return Some(BAREMETAL_RTIC_PUBSUB_PORT);
    }
    Some(port_of(platform, lang, workload))
}

/// XRCE agent UDP port for a baked (platform, lang, workload) coordinate.
pub const fn xrce_agent_port_of(platform: PlatformId, lang: Lang, workload: Workload) -> u16 {
    platform_xrce_base(platform) + workload.port_offset() + lang.port_index() * 100
}

/// [`xrce_agent_port_of`] over a matrix cell.
pub const fn xrce_agent_port(cell: &Cell) -> u16 {
    xrce_agent_port_of(cell.platform, cell.lang, cell.workload)
}

/// ROS (DDS) domain id for a baked (platform, lang, workload) coordinate —
/// the cyclone SPDP-isolation axis. Valid range 1..=232; each platform
/// gets a 21-wide window (7 workload slots × 3 langs), which fits 11
/// platforms exactly.
///
/// "Exactly" is load-bearing, and the enum now holds TWELVE platforms: index 11
/// computes domain 233 and `domains_valid` rejects it. That is deliberate rather
/// than a latent bug — `PlatformId::index` documents that low indices are
/// allocated to platforms that BAKE, and the two that do not (`Fvp`, `Px4`) hold
/// the tail. The gate firing is the signal that the scheme is full and wants
/// narrowing (the workload window is 7 slots wide but no platform uses more than
/// a handful), not that another renumber is due.
pub const fn domain_of(platform: PlatformId, lang: Lang, workload: Workload) -> u8 {
    let w = workload.port_offset() / 10; // 0..=9 → slot
    let slot = if w > 6 { 6 } else { w }; // clamp tail workloads into window
    (1 + platform.index() * 21 + slot * 3 + lang.port_index()) as u8
}

/// [`domain_of`] over a matrix cell.
pub const fn domain(cell: &Cell) -> u8 {
    domain_of(cell.platform, cell.lang, cell.workload)
}

/// How far an XRCE cell's DDS domain sits above its [`domain_of`] slot.
///
/// Issue 2221 — an XRCE-DDS image does not speak DDS itself, its Agent does,
/// and the CLIENT picks the domain the Agent's participant joins
/// (`uxr_buffer_create_participant_bin(..., domain_id, ...)`). Two XRCE images
/// behind DIFFERENT Agent ports therefore still meet on one RTPS bus when they
/// bake the same domain: measured, a Rust listener behind Agent 2400 heard
/// 23 of 23 samples from a C talker behind Agent 2500. The Agent port isolates
/// the client↔Agent hop only.
///
/// Before this shift every Zephyr XRCE image baked no domain at all (domain 0
/// for all nine native_sim cells), and the formula domain it would have taken
/// is its Cyclone sibling's — the same `(platform, lang, workload)`. Nine is
/// three workload slots: native_sim's XRCE cells land on 31–39, beside its
/// Cyclone cells on 22–30. The value has no meaning beyond being free;
/// `allocator_injective_over_matrix` below is what proves it is.
pub const XRCE_DOMAIN_SHIFT: u8 = 9;

/// The DDS domain a baked cell's image joins, for every RMW that HAS one on
/// the wire: Cyclone's own participant, or an XRCE Agent's participant on the
/// client's behalf (issue 2221). Zenoh has no domain on the wire; it gets
/// [`domain_of`], which nothing reads.
pub const fn dds_domain_of(platform: PlatformId, lang: Lang, workload: Workload, rmw: Rmw) -> u8 {
    let base = domain_of(platform, lang, workload);
    match rmw {
        Rmw::Xrce => base + XRCE_DOMAIN_SHIFT - xrce_tail_domain_offset(workload),
        _ => base,
    }
}

/// Issue 2780 -- how far an XRCE cell of a TAIL workload sits BELOW its
/// shifted, clamped slot.
///
/// [`domain_of`] clamps every workload past the seventh slot (port offset 60
/// and up) into slot 6, so two XRCE cells of one (platform, lang) with tail
/// workloads baked one domain: the mps2 idle-wake witness (`IdleWake`, 84),
/// which subscribes to `/chatter`, and the two-managed-node talkers
/// (`Lifecycle`, 80), which publish on it. Each tail workload has a distinct
/// offset, so its last digit tells them apart. It counts DOWN: the shifted
/// slot already sits at the top of the platform's 21-wide window, and counting
/// up ran `IdleWake` into the next platform's (FreertosPosix's Cyclone cell).
/// XRCE only: Cyclone rows state their formula domain as a literal
/// (`west_cyclone_domain`), and moving it would move them; the XRCE rows take
/// theirs from the allocator. `allocator_injective_over_matrix` is what proves
/// the result is free.
pub const fn xrce_tail_domain_offset(workload: Workload) -> u8 {
    let offset = workload.port_offset();
    if offset >= 60 { (offset % 10) as u8 } else { 0 }
}

/// Whether an image of `rmw` puts a participant on the RTPS bus, i.e. whether
/// [`dds_domain_of`] names something on the wire: Cyclone directly, XRCE
/// through its Agent (issue 2221). Zenoh and uORB bake no domain.
///
/// The gates ask a cell only about the resources its RMW uses. Asking every
/// baked cell made `domains_valid` and `ports_in_band` refuse a uORB cell
/// (PX4 SITL, index 12) over arithmetic nothing reads (phase-542 W5).
pub const fn has_dds_domain(rmw: Rmw) -> bool {
    matches!(rmw, Rmw::Cyclonedds | Rmw::Xrce)
}

/// Whether an image of `rmw` dials the router/TCP locator [`port_of`] names.
/// Zenoh does; Cyclone shares the slot without dialling it, so it is checked
/// for collisions but has no band to stay inside of its own; XRCE dials its
/// Agent ([`xrce_agent_port_of`]) instead; uORB dials nothing.
pub const fn dials_router_port(rmw: Rmw) -> bool {
    matches!(rmw, Rmw::Zenoh)
}

/// [`dds_domain_of`] over a matrix cell.
pub const fn dds_domain(cell: &Cell) -> u8 {
    dds_domain_of(cell.platform, cell.lang, cell.workload, cell.rmw)
}

/// Auxiliary image slots: a few demo sets carry MORE runnable image pairs
/// than the workload axis has values (the mps2-an385 bare-metal set runs a
/// BSP pair, an RTIC pair and a large-msg bench off ONE `Pubsub` cell). Each extra pair gets a named slot in the
/// platform window's 300..=390 region — disjoint from every
/// workload+lang offset (max 292) — so the images stop sharing a router
/// and their tests parallelize (the pre-W4 `qemu-baremetal-shared`
/// serialization group existed only for this sharing).
pub const fn aux_port(platform: PlatformId, slot: u16) -> u16 {
    assert!(slot < 10, "aux slot out of the 300..=390 window");
    platform_port_base(platform) + 300 + slot * 10
}

/// mps2-an385 BSP (non-RTIC) pubsub examples
/// (`examples/mps2-an385-baremetal/rust/{talker,listener}`).
/// Since phase-535 W5 the pair cell runs the Rust workspace's
/// `baremetal_{talker,listener}` images on [`port_of`]; the talker witness (a
/// one-package workspace since phase-531 W6) keeps this slot.
pub const BAREMETAL_BSP_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 0);

// Slot 1 held the RTIC mixed-priority pair, retired into the RTIC images by
// phase-535 W6 (its `ffi-sync` reached no code, issue 2417).

/// mps2-an385 large-message bench firmware
/// (`packages/testing/nros-bench/large-msg-baremetal`).
pub const BAREMETAL_LARGE_MSG_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 2);

/// mps2-an385 RTIC generated-entry run-plan image
/// (`packages/testing/nros-tests/bins/rtic-run-plan-e2e`, run by `just qemu
/// test-rtic-main-e2e`). Issue 1865 — the image STATES this port in its
/// `system.toml` and the recipe reads it from there; this constant only keeps
/// the slot out of every other image's way (`allocator_injective_over_matrix`)
/// and `baked_locator`'s test holds the two equal.
pub const BAREMETAL_RTIC_RUN_PLAN_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 3);

/// mps2-an385 RTIC pubsub pair, the `baremetal_{talker,listener}_rtic` images
/// of the Rust workspace's pubsub bringup ([`configured_port_of`], phase-535
/// W6). The `(QemuBaremetal, Rust, Pubsub)` cell's [`port_of`] is the plain
/// pair images' (RFC-0122 D1), so the RTIC configuration takes a slot of its
/// own.
pub const BAREMETAL_RTIC_PUBSUB_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 4);

/// mps2-an385 RTIC levels image, the Rust workspace's `baremetal_levels_rtic`
/// (phase-562 W10): two derived levels on RTIC software tasks. Its
/// `system.toml` states this port as its locator.
pub const BAREMETAL_RTIC_LEVELS_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 5);

/// Bare-metal MPS2-AN385 interrupt-wake image
/// (`packages/testing/nros-tests/bins/isr-wake-baremetal-mps2`, issue 2706): a
/// timer interrupt triggers a guard condition while the executor parks. Its
/// `main.rs` and `system.toml` state this port as its locator.
pub const BAREMETAL_ISR_WAKE_PORT: u16 = aux_port(PlatformId::QemuBaremetal, 6);

/// Zephyr native_sim interrupt-wake image
/// (`packages/testing/nros-tests/bins/isr-wake-zephyr-native-sim`, issue
/// 2706): a timer interrupt triggers a guard condition while the executor
/// parks. Its `fixtures.toml` row states this port as its
/// `west_zenoh_locator`.
pub const ZEPHYR_ISR_WAKE_PORT: u16 = aux_port(PlatformId::ZephyrNativeSim, 0);

/// ThreadX RISC-V `virt` interrupt-wake image
/// (`packages/testing/nros-tests/bins/isr-wake-threadx-riscv64`, issue 2706):
/// the machine-timer interrupt triggers a guard condition while the executor
/// parks. Its `config.toml` and `system.toml` state this port as its locator.
pub const THREADX_ISR_WAKE_PORT: u16 = aux_port(PlatformId::ThreadxRiscv64, 0);

/// NuttX QEMU ARM `virt` interrupt-wake image
/// (`packages/testing/nros-tests/bins/isr-wake-nuttx-qemu-arm`, issue 2706): a
/// watchdog in the timer interrupt triggers a guard condition while the
/// executor parks. Its `main.rs` and `system.toml` state this port as its
/// locator.
pub const NUTTX_ISR_WAKE_PORT: u16 = aux_port(PlatformId::NuttxArm, 0);

/// FreeRTOS + MPS2-AN385 interrupt-wake image
/// (`packages/testing/nros-tests/bins/isr-wake-freertos-mps2`, issue 2696): a
/// timer interrupt triggers a guard condition while the executor parks. Its
/// `config.toml` states this port as its locator.
pub const FREERTOS_ISR_WAKE_PORT: u16 = aux_port(PlatformId::FreertosMps2, 0);

/// The C twin (`packages/testing/nros-tests/bins/isr-wake-freertos-c-mps2`,
/// phase 579 W1b): a C interrupt handler signals a device completion while the
/// executor parks. Its `system.toml` states this port as its locator.
pub const FREERTOS_C_ISR_WAKE_PORT: u16 = aux_port(PlatformId::FreertosMps2, 1);

/// The mps3-an536-freertos (Cortex-R52) Rust talker/listener pair
/// (`packages/testing/nros-tests/bins/pubsub-freertos-an536`, issue #6315).
/// The board has no `PlatformId` of its own (issue #6439), so its pair takes
/// an auxiliary slot in the FreeRTOS window. Both bringups state this port as
/// their locator.
pub const FREERTOS_AN536_PUBSUB_PORT: u16 = aux_port(PlatformId::FreertosMps2, 2);

/// The compact-format C logging image
/// (`packages/testing/nros-tests/bins/logging-smoke-freertos-c-mps2`). Its
/// entry opens a session before the component logs, so it needs a router; its
/// `system.toml` states this port as its locator.
pub const FREERTOS_C_LOGGING_PORT: u16 = aux_port(PlatformId::FreertosMps2, 4);

/// GitHub #7073 -- the trace-capture acceptance image on FreeRTOS on POSIX
/// (`packages/testing/fixtures/trace-capture`, image `freertos_posix`).
pub const TRACE_CAPTURE_FREERTOS_POSIX_PORT: u16 = aux_port(PlatformId::FreertosPosix, 0);

/// GitHub #7073 -- the trace-capture acceptance image on MPS3-AN536 under QEMU
/// (image `an536`). On `FreertosMps2`'s window, as the board's other cells are
/// (it has no platform axis of its own).
pub const TRACE_CAPTURE_AN536_PORT: u16 = aux_port(PlatformId::FreertosMps2, 5);

/// GitHub #7073 -- the same image with an 8-record ring (image
/// `an536_small_ring`), read from guest memory. A slot of its own, so it runs
/// beside the image above.
pub const TRACE_CAPTURE_AN536_SMALL_RING_PORT: u16 = aux_port(PlatformId::FreertosMps2, 6);

/// GitHub #6820 -- the pass-tail handoff's negative control, the image that
/// holds the executor's lock across the whole tail
/// (`packages/testing/fixtures/pass-tail-handoff`, image `handoff_whole`). A
/// slot of its own, so it runs beside its positive on [`port_of`].
pub const PASS_TAIL_HANDOFF_WHOLE_PORT: u16 = aux_port(PlatformId::FreertosMps2, 7);

/// Does this cell's image BAKE its isolation values at build time?
///
/// Native cells are ephemeral (runtime ports, `unique_ros_domain_id`); every
/// other runtime cell bakes. The one predicate both the injectivity gate and
/// [`isolation_table`] select by, so the table the build reads is exactly the
/// set the gate proved collision-free.
pub fn is_baked(cell: &Cell) -> bool {
    use crate::matrix::{Kind, Tier};
    !matches!(cell.platform, PlatformId::Linux)
        && matches!(cell.tier, Tier::Runtime)
        && !matches!(cell.kind, Kind::Interop)
        // phase-510 — a CONFIGURED cell shares its default-build sibling's
        // (platform, lang, workload) and so its formula port; its image is
        // a different fixture, which carries its own locator.
        && cell.config.is_empty()
        && !dials_aux_slot(cell)
}

/// Issue #6315 — a cell whose images state an AUXILIARY-slot locator instead
/// of the formula port, for the reason a configured cell does: it shares a
/// (platform, lang, workload) with a cell that holds the formula port.
///
/// The one such cell is the mps3-an536 Rust pair
/// ([`FREERTOS_AN536_PUBSUB_PORT`]). It sits on `FreertosMps2`'s coordinates
/// because the board has no `PlatformId` (issue #6439), and the port formula
/// has no kind term, so `Pubsub/Workspace` computes mps2's `Pubsub/Example`
/// port. A board axis retires this predicate.
pub fn dials_aux_slot(cell: &Cell) -> bool {
    use crate::matrix::{Kind, Lang, Workload};
    cell.platform == PlatformId::FreertosMps2
        && cell.lang == Lang::Rust
        && cell.rmw == Rmw::Zenoh
        && cell.workload == Workload::Pubsub
        && matches!(cell.kind, Kind::Workspace)
}

/// The `rmw = "..."` token `examples/fixtures.toml` spells an RMW with.
///
/// Local to the table on purpose: `matrix::Rmw` has no blessed spelling
/// (`Cyclonedds` is `"cyclone"` to the native example consumers), and this is
/// the MANIFEST's vocabulary, the one a fixture row and the leaf builder use.
const fn manifest_rmw_token(rmw: Rmw) -> &'static str {
    match rmw {
        Rmw::Zenoh => "zenoh",
        Rmw::Cyclonedds => "cyclonedds",
        Rmw::Xrce => "xrce",
        Rmw::Uorb => "uorb",
        Rmw::Local => "local",
    }
}

/// Issue 2251 — every baked cell's isolation values, for a BUILD to read.
///
/// One line per (fixture platform token, lang, rmw, workload), tab-separated:
///
/// ```text
/// <platform-token>  <lang>  <rmw>  <Workload>  <router port>  <xrce agent port>  <dds domain>
/// ```
///
/// The router port is `-` unless the RMW is zenoh, the Agent port `-` unless it
/// is XRCE. The domain is always stated: Cyclone and XRCE put it on the RTPS
/// bus, and a zenoh image still bakes it (rmw_zenoh scopes key expressions by
/// it, which is why a host peer must join the same one).
///
/// This is how the formulas above reach a fixture build without a second
/// spelling: `zephyr-fixture-leaves.sh` used to recompute them in bash
/// (`2400 + lang_offset + variant_offset`, `22 + variant_idx * 3 + lang_idx`),
/// and nothing compared the two, so a formula edit here would have left every
/// image baking the old numbers while the injectivity gate kept proving the
/// new ones. The build now asks `cell-isolation`, which prints this.
///
/// Sorted and de-duplicated, so the output is stable and a key appears once.
pub fn isolation_table() -> String {
    use std::{collections::BTreeSet, fmt::Write as _};
    let mut lines = BTreeSet::new();
    for c in crate::matrix::CELLS.iter().filter(|c| is_baked(c)) {
        for token in c.platform.fixture_tokens() {
            // A column the cell's RMW does not dial is `-`, so no build can
            // bake a router port into a DDS image or an Agent port into a
            // zenoh one and have it look meaningful.
            let router = match c.rmw {
                Rmw::Zenoh => port(c).to_string(),
                _ => "-".to_string(),
            };
            let agent = match c.rmw {
                Rmw::Xrce => xrce_agent_port(c).to_string(),
                _ => "-".to_string(),
            };
            lines.insert(format!(
                "{token}\t{}\t{}\t{:?}\t{router}\t{agent}\t{}",
                c.lang.as_str(),
                manifest_rmw_token(c.rmw),
                c.workload,
                dds_domain(c),
            ));
        }
    }
    let mut out = String::new();
    for l in lines {
        let _ = writeln!(out, "{l}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matrix::CELLS;
    use std::collections::HashMap;

    fn baked(cell: &&Cell) -> bool {
        is_baked(cell)
    }

    /// Issue 2251 — a key the build looks up appears ONCE. Two lines for one
    /// (token, lang, rmw, workload) would make the build's answer depend on
    /// which line it read last.
    #[test]
    fn isolation_table_keys_are_unique() {
        let table = isolation_table();
        let mut seen = std::collections::HashSet::new();
        for line in table.lines() {
            let key: Vec<&str> = line.split('\t').take(4).collect();
            assert!(seen.insert(key.clone()), "duplicate isolation key {key:?}");
        }
        assert!(
            table
                .lines()
                .any(|l| l.starts_with("zephyr\trust\txrce\tPubsub\t")),
            "the native_sim role leaves' cells are missing from the table:\n{table}"
        );
    }

    /// THE RFC-0051 guarantee: the allocator is injective over every
    /// baked runtime cell — two distinct cells never share a port or a
    /// (rmw-relevant) domain. Extending any axis re-proves this here.
    #[test]
    fn allocator_injective_over_matrix() {
        let mut ports: HashMap<u16, &Cell> = HashMap::new();
        let mut domains: HashMap<u8, &Cell> = HashMap::new();
        for c in CELLS.iter().filter(baked) {
            let p = port(c);
            if let Some(prev) = ports.insert(p, c) {
                // Same-cell zenoh/cyclone pairs may share the TCP port
                // slot (cyclone doesn't dial it); only same-RMW clashes
                // are real.
                assert!(prev.rmw != c.rmw, "port collision {p}: {prev:?} vs {c:?}");
            }
            // Issue 2221 — every RMW whose image puts a participant on the
            // RTPS bus: Cyclone directly, XRCE through its Agent. Checking
            // Cyclone alone let all nine Zephyr XRCE cells share domain 0.
            if has_dds_domain(c.rmw) {
                let d = dds_domain(c);
                if let Some(prev) = domains.insert(d, c) {
                    panic!("domain collision {d}: {prev:?} vs {c:?}");
                }
            }
        }
        // Aux slots live outside every workload+lang offset by
        // construction; assert it anyway so a formula change can't
        // silently overlap them.
        for aux in [
            BAREMETAL_BSP_PORT,
            BAREMETAL_LARGE_MSG_PORT,
            BAREMETAL_RTIC_RUN_PLAN_PORT,
            BAREMETAL_RTIC_PUBSUB_PORT,
            BAREMETAL_RTIC_LEVELS_PORT,
            FREERTOS_ISR_WAKE_PORT,
            FREERTOS_C_ISR_WAKE_PORT,
            FREERTOS_C_LOGGING_PORT,
            PASS_TAIL_HANDOFF_WHOLE_PORT,
            THREADX_ISR_WAKE_PORT,
            NUTTX_ISR_WAKE_PORT,
            BAREMETAL_ISR_WAKE_PORT,
            ZEPHYR_ISR_WAKE_PORT,
        ] {
            assert!(
                !ports.contains_key(&aux),
                "aux port {aux} collides with a matrix cell"
            );
        }
    }

    /// Ports a cell's image dials stay inside the documented band and off
    /// well-known ports.
    #[test]
    fn ports_in_band() {
        for c in CELLS.iter().filter(baked) {
            if dials_router_port(c.rmw) {
                let p = port(c);
                assert!((7000..12000).contains(&p), "port {p} out of band for {c:?}");
            }
            if matches!(c.rmw, Rmw::Xrce) {
                let p = xrce_agent_port(c);
                assert!(
                    (2000..7000).contains(&p),
                    "agent port {p} out of band for {c:?}"
                );
            }
        }
    }

    /// Domains a cell's image joins stay DDS-valid.
    #[test]
    fn domains_valid() {
        for c in CELLS.iter().filter(baked).filter(|c| has_dds_domain(c.rmw)) {
            let d = dds_domain(c);
            assert!((1..=232).contains(&d), "domain {d} invalid for {c:?}");
        }
    }

    /// W4 emitter — prints the full bake table (one row per baked runtime
    /// cell) so the fixture-side bakes (fixtures.toml, Cargo deploy
    /// metadata, zephyr-fixture-leaves.sh, just/threadx-*.just) can be
    /// regenerated/diffed by eye:
    /// `cargo test -p nros-tests --lib alloc::tests::print_bake_table -- --nocapture`
    ///
    /// It asserts the one property a reader of the table relies on — that there
    /// IS a table. A test whose effects are exhausted by printing passes on
    /// every tree, including one where the `baked` filter selects nothing
    /// (issue 1544; `check-no-vacuous-tests`).
    #[test]
    fn print_bake_table() {
        let rows = CELLS.iter().filter(baked).count();
        assert!(rows > 0, "no baked runtime cell — the bake table is empty");
        println!(
            "platform            lang   rmw         workload        kind       port   xrce  domain"
        );
        for c in CELLS.iter().filter(baked) {
            println!(
                "{:<19} {:<6} {:<11} {:<15} {:<10} {:<6} {:<5} {}",
                format!("{:?}", c.platform),
                format!("{:?}", c.lang),
                format!("{:?}", c.rmw),
                format!("{:?}", c.workload),
                format!("{:?}", c.kind),
                port(c),
                xrce_agent_port(c),
                dds_domain(c)
            );
        }
        println!(
            "aux: baremetal bsp={BAREMETAL_BSP_PORT} \
             large-msg={BAREMETAL_LARGE_MSG_PORT} rtic-run-plan={BAREMETAL_RTIC_RUN_PLAN_PORT} \
             rtic-pubsub={BAREMETAL_RTIC_PUBSUB_PORT} rtic-levels={BAREMETAL_RTIC_LEVELS_PORT}"
        );
    }
}
