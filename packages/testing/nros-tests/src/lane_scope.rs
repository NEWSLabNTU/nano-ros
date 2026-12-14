//! Does THIS run's lane admit a given platform? — issue 0571.
//!
//! `scripts/test/lane-filter.sh linux` narrows a tier-1 run by excluding test
//! BINARY names and TEST names that carry a platform token. Issue 0357 already
//! recorded that binary exclusion alone is not enough, because the matrix
//! consumers put every platform's cases in one generically-named binary, and
//! added the test-name exclusion to cover it.
//!
//! Five consumers escape BOTH halves, because consolidation went one step
//! further: `entry_e2e entry_matrix`, `realtime_sched_tasks_e2e realtime_sched_tasks`,
//! `multihost_e2e multihost`, `roundtrip_xprocess_e2e roundtrip_xprocess` and
//! `sched_dims_applied_e2e sched_dims_applied` are ONE test each, iterating
//! every platform cell in a single process. No name filter can reach inside a
//! test, so on a tier-1 host every image that happens to exist gets booted —
//! and every image that does NOT exist is a silently absent cell, which is how
//! `realtime_sched_tasks` reported a 12-second PASS while running 1 of its 16 rows.
//!
//! The fifth was found the hard way (issue 0630) and is why [`CONSUMERS`] is
//! now DATA with a test behind it rather than a sentence in this paragraph.
//! `sched_dims_applied` is phase-329 W2's consolidation of ten `*_applied.rs`
//! files — the same shape as the other four, created by the same move, and
//! simply not on anyone's list. On a host with no Zephyr workspace it reached
//! its zephyr cells, found no west-built image, and PANICKED rather than
//! skipped, because `NROS_TEST_SCOPE` being set means a gate already promised
//! the fixtures exist (issue 0584). So tier 1 — "the tier anyone can afford
//! per task" — could not go green there at all.
//!
//! That is the issue-0328 shape: a fix applied at the sites where the symptom
//! was seen. The remedy CLAUDE.md prescribes is a gate that covers the class,
//! which is `tests::every_cell_iterating_test_is_classified`.
//!
//! So the narrowing happens where the platform is actually known: in the cell
//! list. This is the run-scope twin of
//! [`crate::fixtures::lane::require_coord_in_lane`], which does the same job
//! for tier 2's coordinate scoping — same principle (issue 0482): a lane that
//! cannot be expressed as a name filter must be applied at the point where the
//! test binds to a platform.
//!
//! **An un-narrowed run means ALL.** A bare `cargo nextest` runs everything —
//! this module only ever narrows a run that explicitly asked to be narrowed.
//!
//! # Issue 1684 — keyed on the run's COORDINATES now, not `NROS_TEST_SCOPE`
//!
//! This read `NROS_TEST_SCOPE=linux` (host board only), which no recipe has
//! set since phase-395 W19 moved tier 1 to coordinate scoping
//! (`NROS_TEST_COORDS`). So under every lane `admits` answered "yes" for
//! everything, and the five consumers below booted whatever image happened to
//! exist — `baremetal_board_run_executes_run_plan` ran QEMU for 11 s and failed
//! on a MISSING fixture in a tier-1 run that selects no baremetal coordinate.
//! The question is now the one every other lane predicate asks:
//! [`crate::fixtures::lane::platform_admitted`] — does the run select ANY
//! coordinate on this platform? (Per-row precision stays with the resolver.)

use crate::matrix::PlatformId;

/// Whether this run's lane admits `platform`: `true` when the run selects at
/// least one coordinate on it, or is not narrowed at all.
pub fn admits(platform: PlatformId) -> bool {
    crate::fixtures::lane::platform_admitted(platform)
}

/// [`admits`] with the run's coordinates supplied, so both arms are testable in
/// one process (a `OnceLock`-latched env read can only ever be exercised in one
/// direction per test binary). `None` = un-narrowed = admit.
pub fn coords_admit(
    coords: Option<&std::collections::BTreeSet<crate::fixtures::lane::Coord>>,
    platform: PlatformId,
) -> bool {
    coords.is_none_or(|c| crate::fixtures::lane::platforms_selected(&[platform], c))
}

/// Test files that iterate platform-varying cells in ONE test and must
/// therefore narrow with [`admits`] — a name filter cannot reach inside them.
///
/// Data, not prose, because prose is what let `sched_dims_applied` be the
/// fifth (issue 0630). Paired with [`EXEMPT`] by
/// `tests::every_cell_iterating_test_is_classified`, which recomputes the
/// candidate set from the sources and refuses anything in neither list.
pub const CONSUMERS: &[&str] = &[
    "entry_e2e.rs",
    "typed_carrier_e2e.rs",
    "multihost_e2e.rs",
    "realtime_sched_tasks_e2e.rs",
    "roundtrip_xprocess_e2e.rs",
    "sched_dims_applied_e2e.rs",
];

/// Files that read a cell's platform but need no narrowing, each with the
/// reason — an exemption is a claim, and an unexplained one is how a real
/// consumer gets waved through.
pub const EXEMPT: &[(&str, &str)] = &[
    (
        "matrix_fixture_coverage.rs",
        "a coverage GATE over the tables: it reads every cell's platform and          boots nothing, so no lane can make one of them unavailable",
    ),
    (
        "sched_dims_model_coverage.rs",
        "the same, for the sched-dim tables",
    ),
    (
        "linux_example_pubsub_e2e.rs",
        "filters to `PlatformId::Linux` before doing anything, so its cell set          is the host board by construction and `admits` would be a no-op",
    ),
    (
        "linux_example_reqresp_e2e.rs",
        "the same, for the request/response cells",
    ),
    (
        "linux_example_executor_bound_node_e2e.rs",
        "the same, for the ExecutorBoundNode cell: `is_executor_bound_node_cell` \
         requires `PlatformId::Linux`, and both the test and its tripwire read \
         cells only through that predicate, so no non-host fixture is reachable",
    ),
    (
        "linux_example_custom_link_e2e.rs",
        "the same, for the CustomLink cell: `is_custom_link_cell` requires \
         `PlatformId::Linux`, and the test and its tripwire read cells only \
         through that predicate",
    ),
    (
        "chain_merges_e2e.rs",
        "the same, for the ChainMerges cell (GitHub #6656): `is_chain_merges_cell` \
         requires `PlatformId::Linux`, and the test and its tripwire read cells \
         only through that predicate",
    ),
    (
        "lane_build_covers_run.rs",
        "a lane-contract GATE: it reads the violation-channel cells' platforms \
         to name their coordinates in the tier-2 build, and boots nothing",
    ),
];

/// The one-line reason a cell was dropped, for the summary a consumer prints.
///
/// Never silent: a lane that skips 15 of 16 rows must SAY so, or the green is
/// indistinguishable from a green that ran them (issue 0445's rule, and the
/// half of 0571 that made a red cell invisible for months).
pub fn skip_note(platform: PlatformId, lang: &str) -> String {
    format!(
        "{}/{lang}: out of lane (this run's {} selects no {platform:?} coordinate)",
        platform.just_module(),
        crate::fixtures::lane::RUN_COORDS_ENV,
    )
}

// ---------------------------------------------------------------------------
// Host capabilities a lane does not claim — issue 1758.
// ---------------------------------------------------------------------------

/// The env var naming the host capabilities this run's lane does NOT claim.
///
/// A comma-separated list of [`Capability`] tokens. Unset ⇒ the lane claims
/// every capability, which is the same "absent means everything" reading as
/// `NROS_TEST_COORDS`: a bare `cargo nextest` asserts it can run every test.
///
/// Why a lane needs this at all: the coordinate axis (platform, lang, rmw)
/// cannot say "this lane has no stock ROS 2 peer". Tier 1 runs on a
/// self-hosted container that carries the zenoh router and no ROS 2 CLI, so
/// 61 interop tests "skipped" there as a missing capability and read as a pass
/// for months — the run did less than it claimed. The cure is never to
/// tolerate the skip; it is for the lane to SAY it does not claim ROS 2, which
/// makes those tests deselections (counted, attributable, the same on every
/// host), and every lane that does not say so FAILS when ROS 2 is absent.
pub const UNCLAIMED_ENV: &str = "NROS_TEST_UNCLAIMED";

/// A host capability a lane may decline to claim.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Capability {
    /// A ROS 2 install beyond the router: the `ros2` CLI, stock RMW
    /// implementations, ament message packages — i.e. a stock ROS 2 peer.
    /// The zenoh router (`rmw_zenohd`) is NOT this: every lane that runs a
    /// zenoh cell provisions it (issue 1695), so its absence always fails.
    Ros2,
    /// A host network BRIDGE an emulated guest can join (RFC-0103 D10a,
    /// phase-497 W3): the `qemu-br` device `scripts/qemu/setup-network.sh`
    /// creates, and a `qemu-bridge-helper` allowed to attach to it. Both need
    /// root to provision, so no unprivileged lane (and no self-hosted runner,
    /// which is `--cap-drop ALL`) has one, and no lane claims it; a run that
    /// does claim it reaches the probe and fails when it is absent.
    HostBridge,
    /// Real-time scheduling on the host (phase-162 W1): the process may
    /// select `SCHED_FIFO` and `SCHED_DEADLINE`, i.e. it holds
    /// `CAP_SYS_NICE`. Granting it needs root (`setcap cap_sys_nice+ep` on
    /// the binary, or a runner started with `--cap-add SYS_NICE`), so no
    /// unprivileged lane and no self-hosted runner (`--cap-drop ALL`) has it,
    /// and no lane claims it. Without it the kernel refuses every level's
    /// priority and budget, so a test of preemption or of a kernel budget
    /// would measure the default policy instead.
    RtScheduling,
}

impl Capability {
    /// The token a lane writes in [`UNCLAIMED_ENV`].
    pub const fn token(self) -> &'static str {
        match self {
            Capability::Ros2 => "ros2",
            Capability::HostBridge => "host-bridge",
            Capability::RtScheduling => "rt-sched",
        }
    }

    const ALL: &[Capability] = &[
        Capability::Ros2,
        Capability::HostBridge,
        Capability::RtScheduling,
    ];
}

/// Parse an [`UNCLAIMED_ENV`] value. An unknown token is a HARD error: a typo
/// would otherwise claim the capability by omission and turn the lane's whole
/// ROS 2 half red for a reason nobody wrote down.
pub fn parse_unclaimed(value: &str) -> Vec<Capability> {
    value
        .split(',')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(|t| {
            Capability::ALL
                .iter()
                .copied()
                .find(|c| c.token() == t)
                .unwrap_or_else(|| {
                    panic!(
                        "{UNCLAIMED_ENV} names unknown capability {t:?}; known: {:?}",
                        Capability::ALL
                            .iter()
                            .map(|c| c.token())
                            .collect::<Vec<_>>()
                    )
                })
        })
        .collect()
}

/// Does this run's lane claim `cap`?
pub fn claims(cap: Capability) -> bool {
    std::env::var(UNCLAIMED_ENV).map_or(true, |v| !parse_unclaimed(&v).contains(&cap))
}

/// Lane-skip unless this run claims a stock ROS 2 install. Called FIRST by
/// every ROS 2 precondition helper, before any probe, so a lane that does not
/// claim ROS 2 deselects the test on every host alike — and a lane that does
/// claim it reaches the probe, which fails when ROS 2 is absent.
pub fn require_ros2_claimed() {
    if !claims(Capability::Ros2) {
        crate::lane_skip!(
            "needs a stock ROS 2 install; this lane does not claim it ({UNCLAIMED_ENV} contains `ros2`)"
        );
    }
}

/// Lane-skip unless this run claims a host bridge (phase-497 W3) — the
/// counterpart of [`require_ros2_claimed`], called before any probe.
pub fn require_host_bridge_claimed() {
    if !claims(Capability::HostBridge) {
        crate::lane_skip!(
            "NOT VERIFIED: needs a host bridge (`qemu-br`, root-provisioned); this lane does \
             not claim it ({UNCLAIMED_ENV} contains `host-bridge`)"
        );
    }
}

/// Lane-skip unless this run claims real-time scheduling (phase-162 W1) --
/// the counterpart of [`require_ros2_claimed`], called before any probe. A
/// run that claims it and then finds the kernel refusing `SCHED_FIFO` or
/// `SCHED_DEADLINE` fails with [`crate::unmet!`].
pub fn require_rt_sched_claimed() {
    if !claims(Capability::RtScheduling) {
        crate::lane_skip!(
            "NOT VERIFIED: needs real-time scheduling (CAP_SYS_NICE: a container granted SYS_NICE, or setcap); this lane \
             does not claim it ({UNCLAIMED_ENV} contains `rt-sched`)"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unclaimed_parses_tokens_and_tolerates_spacing() {
        assert_eq!(parse_unclaimed(""), vec![]);
        assert_eq!(parse_unclaimed(" ros2 ,"), vec![Capability::Ros2]);
        assert_eq!(
            parse_unclaimed("ros2,host-bridge"),
            vec![Capability::Ros2, Capability::HostBridge]
        );
        assert_eq!(
            parse_unclaimed("host-bridge,rt-sched"),
            vec![Capability::HostBridge, Capability::RtScheduling]
        );
    }

    #[test]
    #[should_panic(expected = "unknown capability")]
    fn an_unknown_unclaimed_token_is_refused() {
        parse_unclaimed("ros");
    }

    /// Issue 0630 — every test that iterates platform-varying cells is either
    /// a [`CONSUMERS`] entry that calls [`admits`], or an [`EXEMPT`] one with a
    /// stated reason. Nothing may be in neither.
    ///
    /// The candidate set is RECOMPUTED from the sources rather than listed
    /// twice: a file that reads a cell list AND reads a cell's `.platform` is a
    /// candidate. That predicate is deliberately generous — it catches the
    /// coverage gates too, which is why `EXEMPT` exists and why each entry
    /// carries a reason. A gate whose candidate set is itself hand-maintained
    /// would be the defect it is checking for (issue 0196: a gate narrower
    /// than the rule it enforces).
    #[test]
    fn every_cell_iterating_test_is_classified() {
        let dir = crate::project_root().join("packages/testing/nros-tests/tests");
        let mut candidates: Vec<(String, String)> = Vec::new();
        for entry in std::fs::read_dir(&dir).expect("tests/ is readable") {
            let path = entry.expect("readable dir entry").path();
            if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                continue;
            }
            let Ok(body) = std::fs::read_to_string(&path) else {
                continue;
            };
            let iterates_cells = ["matrix::CELLS", "SCHED_CELLS", "interop::CELLS"]
                .iter()
                .any(|needle| body.contains(needle));
            // `<binding>.platform` — a cell's platform being read, which is what
            // makes a file capable of booting more than one board.
            let reads_platform = body
                .match_indices(".platform")
                .any(|(i, _)| body[..i].ends_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
            if iterates_cells && reads_platform {
                let name = path
                    .file_name()
                    .expect("a file")
                    .to_string_lossy()
                    .into_owned();
                candidates.push((name, body));
            }
        }
        assert!(
            !candidates.is_empty(),
            "the candidate predicate matched NOTHING — it has rotted, and a \
             gate that matches nothing passes forever"
        );

        let mut unclassified: Vec<&str> = Vec::new();
        let mut silent_consumers: Vec<&str> = Vec::new();
        for (name, body) in &candidates {
            let listed = CONSUMERS.contains(&name.as_str());
            let exempt = EXEMPT.iter().any(|(f, _)| f == name);
            if !listed && !exempt {
                unclassified.push(name);
            }
            if listed && !body.contains("lane_scope::admits") {
                silent_consumers.push(name);
            }
        }

        assert!(
            unclassified.is_empty(),
            "these tests iterate platform-varying cells and are in neither \
             `lane_scope::CONSUMERS` nor `EXEMPT`: {unclassified:?}\n\
             \n\
             A test like this cannot be narrowed by a name filter (issue 0357), \
             so under a coordinate-scoped lane it reaches every platform's \
             cells. A missing non-host fixture then PANICS rather than skips \
             (issue 0584 — the scope var means a gate already promised the \
             fixtures), so tier 1 cannot go green on a host without that \
             platform's toolchain. That is issue 0630.\n\
             \n\
             Add `if !nros_tests::lane_scope::admits(c.platform) {{ … }}` to the \
             cell loop and list it in CONSUMERS — or add it to EXEMPT with the \
             reason it needs no narrowing."
        );
        assert!(
            silent_consumers.is_empty(),
            "these are listed in `lane_scope::CONSUMERS` but never call \
             `lane_scope::admits`: {silent_consumers:?}\n\
             The list is a claim about behaviour; a member that does not narrow \
             makes it a comment."
        );

        // Both lists name real files. A stale entry is how a list stops
        // describing the tree while still passing.
        for name in CONSUMERS {
            assert!(
                dir.join(name).is_file(),
                "lane_scope::CONSUMERS names a file that no longer exists: {name}"
            );
        }
        for (name, why) in EXEMPT {
            assert!(
                dir.join(name).is_file(),
                "lane_scope::EXEMPT names a file that no longer exists: {name}"
            );
            assert!(
                !why.trim().is_empty(),
                "lane_scope::EXEMPT entry {name} has no reason"
            );
        }
    }

    fn coords(platforms: &[&str]) -> std::collections::BTreeSet<crate::fixtures::lane::Coord> {
        platforms
            .iter()
            .map(|p| (p.to_string(), "rust".to_string(), "zenoh".to_string()))
            .collect()
    }

    /// Issue 1684 — tier 1's own shape: linux + zephyr + threadx-linux
    /// coordinates. The platforms it selects are admitted; baremetal (the
    /// measured false boot), NuttX and the rest are not.
    #[test]
    fn a_coordinate_lane_admits_exactly_its_platforms() {
        let tier1 = coords(&["linux", "zephyr", "threadx-linux"]);
        for p in [
            PlatformId::Linux,
            PlatformId::ZephyrNativeSim,
            PlatformId::ThreadxLinux,
        ] {
            assert!(coords_admit(Some(&tier1), p), "{p:?} is in tier 1");
        }
        for p in [
            PlatformId::QemuBaremetal,
            PlatformId::NuttxArm,
            PlatformId::NuttxRiscv,
            PlatformId::FreertosMps2,
            PlatformId::ThreadxRiscv64,
            PlatformId::Px4,
        ] {
            assert!(!coords_admit(Some(&tier1), p), "{p:?} is not in tier 1");
        }
    }

    #[test]
    fn an_unnarrowed_run_admits_everything() {
        for p in [PlatformId::Linux, PlatformId::NuttxArm, PlatformId::Px4] {
            assert!(
                coords_admit(None, p),
                "an un-narrowed run must not narrow {p:?}"
            );
        }
    }
}
