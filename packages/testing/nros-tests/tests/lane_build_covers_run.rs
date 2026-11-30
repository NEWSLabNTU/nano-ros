//! Issue 0482 — a lane's fixture BUILD must cover the tests that lane RUNS.
//!
//! # The defect
//!
//! `just build-test-fixtures lane=tier2` succeeded, wrote its stamp, and
//! satisfied `_require-fixtures`. `just ci-matrix` then produced ~231 failures,
//! nearly all "Test fixture is STALE" / not-found, because `ci-matrix` invokes
//! `test-all` with no `NROS_TEST_SCOPE` — the whole suite runs, and 34 of the 47
//! fixture coordinates had never been built.
//!
//! Two questions were being answered from one lane name:
//!
//! * which fixtures must be **FRESH** — the lane's cell cover, legitimately
//!   narrow; that narrowing is tier 2's entire saving;
//! * which fixtures must **EXIST** — a property of the RUN.
//!
//! `nros_lane_build_lane` is the mapping from the first to the second.
//! `CiLane::run_scope` is its declaration, next to the cell selection. This file
//! is the gate that keeps them equal AND pins the concrete regression, because a
//! consistency check alone would pass just as happily if both sides said
//! "tier 2 builds tier 2".
//!
//! # Why it drives the shell rather than re-implementing it
//!
//! `_require-fixtures` runs `scripts/build/fixture-lane.sh`, so that is the
//! thing whose behaviour matters. Every assertion below execs the real function
//! against a temporary stamp (`NROS_FIXTURE_STAMP` is overridable for exactly
//! this). Pure bash on both sides — nothing here compiles a fixture or a binary.

use std::{collections::BTreeSet, path::PathBuf, process::Command};

/// Run a snippet with `fixture-lane.sh` sourced. Returns (exit code, stdout+stderr).
fn lane_sh(snippet: &str, stamp: Option<&str>) -> (i32, String) {
    lane_sh_env(snippet, stamp, &[])
}

/// [`lane_sh`] with extra environment. phase-340 W3 made
/// `nros_fixtures_stamp_require` also check that a narrow build is paired with a
/// narrowed RUN (`NROS_TEST_COORDS`), so tests that exercise the coverage logic
/// have to supply it — and the tests that exercise the PAIRING requirement
/// deliberately do not.
fn lane_sh_env(snippet: &str, stamp: Option<&str>, env: &[(&str, &str)]) -> (i32, String) {
    let root = nros_tests::project_root();
    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(format!(
            "set -u; source scripts/build/fixture-lane.sh; {snippet}"
        ))
        .current_dir(&root);
    // The child must not INHERIT the lane environment. `ci-matrix` exports
    // NROS_TEST_COORDS (that is the whole point of W3), so a test asserting
    // "unset is refused" passed standalone and FAILED inside a real run — the
    // child saw the ambient value and the guard correctly declined to refuse.
    // A guard that reads green in isolation while the hole is open in situ is
    // worse than no guard, so the helper now OWNS these variables: cleared
    // first, then set only by an explicit `env` entry below.
    for k in [
        "NROS_TEST_COORDS",
        "NROS_FIXTURE_LANE",
        "NROS_FIXTURE_STAMP",
        "NROS_LANE_MODULE",
    ] {
        cmd.env_remove(k);
    }
    if let Some(s) = stamp {
        cmd.env("NROS_FIXTURE_STAMP", s);
    }
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.output().expect("run fixture-lane.sh");
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(-1), text)
}

/// The `lane-coords` binary, PREBUILT — never `cargo run`.
///
/// Issue 0523 part B. This helper used to call `nros_lane_coords_file <lane>`,
/// whose body is `cargo run -q -p nros-tests --bin lane-coords`. That is correct
/// inside a BUILD (`build-test-fixtures`, `ci-matrix`) and wrong inside a test:
/// `lane-coords` lives in `nros-tests`, so ANY edit to this crate invalidates it
/// and the next run recompiles the whole package before writing a byte — the
/// function's own comment says "COMPILES for seconds-to-minutes". Three cases
/// here then blew the 60 s per-test timeout, which is how they read as hangs.
///
/// CLAUDE.md: no compilation inside tests. The binary is a build-stage artifact;
/// this consumes it and skips (loudly, with the remedy) when it is absent,
/// rather than building it here.
fn lane_coords_bin() -> PathBuf {
    let target = nros_tests::project_root().join("target");
    // NEWEST, not a preferred profile. Picking `nros-fast-release` first looked
    // tidy and selected an ELEVEN-DAY-OLD artifact that answered `tier2` with 12
    // coordinates where the current sources say 13 — a museum binary, and the
    // comparison against it failed with a drift report that blamed the guard.
    //
    // Freshness needs no check of its own: `lane-coords` is a bin of THIS
    // package, so `cargo nextest run -p nros-tests` rebuilds it in the build
    // phase before any test runs (verified twice — an artifact backdated to 2020
    // came back stamped today during the run, and re-verified under a `--test
    // <names>`-FILTERED run for issue 1314, where a filter that selects only
    // test targets might plausibly have skipped the bins and does not).
    //
    // EVERY profile dir, though, not a hardcoded three — issue 1314. This listed
    // `["nros-fast-release", "debug", "release"]` and the repo's development
    // default is none of them: `nros_cargo_profile::DEFAULT_PROFILE` is
    // `nros-relwithdebinfo`. So the binary the paragraph above correctly says is
    // always rebuilt was being looked for somewhere it never lands, and this
    // either skipped or selected a stale `target/debug/lane-coords` left by an
    // earlier plain `cargo test` — precisely the museum-binary hazard the note
    // below warns about, created by the list it was written beside. A directory
    // scan cannot drift when the profile table moves.
    let newest = std::fs::read_dir(&target)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path().join("lane-coords"))
        .filter(|p| p.is_file())
        .filter_map(|p| p.metadata().and_then(|m| m.modified()).ok().map(|t| (t, p)))
        .max_by_key(|(t, _)| *t);
    match newest {
        Some((_, bin)) => bin,
        None => nros_tests::unmet!(
            "lane-coords not prebuilt under any {}/<profile>/ — run \
             `just test-lane-contracts` (which builds it) or `just build`. This \
             test must NOT compile it (issues 0523, 1314).",
            target.display()
        ),
    }
}

/// The lane's coordinate set, written where the caller can read it — the same
/// content `just ci-matrix` exports as `NROS_TEST_COORDS`.
///
/// Produced by RUNNING the prebuilt selector, so a test still cannot pass
/// against a coordinate set the recipe would never produce; only the compile
/// moved out.
fn lane_coords_file(lane: &str) -> String {
    let out = Command::new(lane_coords_bin())
        .arg(lane)
        .current_dir(nros_tests::project_root())
        .output()
        .expect("run prebuilt lane-coords");
    assert!(
        out.status.success(),
        "lane-coords {lane} failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(
        !body.trim().is_empty(),
        "lane '{lane}' selected zero coordinates — the same refusal \
         `nros_lane_coords_file` makes"
    );
    let path = tmpdir().join(format!("lane-coords-{lane}.txt"));
    std::fs::write(&path, body).expect("write lane coords");
    path.display().to_string()
}

/// Write a stamp in the format `nros_fixtures_stamp_write` produces.
fn write_stamp(dir: &std::path::Path, lane: &str, coords: &[&str]) -> PathBuf {
    let path = dir.join(format!(".fixtures-built-{lane}"));
    let mut body = String::from("# nano-ros fixture build stamp (test)\n");
    body.push_str("built_at=2026-08-07T00:00:00Z\n");
    body.push_str(&format!("lane={lane}\n"));
    for c in coords {
        body.push_str(&format!("coord={c}\n"));
    }
    std::fs::write(&path, body).expect("write stamp");
    path
}

/// A scratch directory PER TEST, not per process — issue 1314.
///
/// This was keyed on `std::process::id()` alone, which is per-test only under
/// nextest. Under plain `cargo test` every case in this file shares one process
/// and runs on its own thread, so they shared one directory — and three cases
/// write `.fixtures-built-tier2` into it and then `remove_file` it. Measured on
/// `origin/main`: 8 of 11 passed, and the two extra failures were
/// `sed: can't read …/.fixtures-built-tier2: No such file or directory` and an
/// empty (mid-`fs::write`, i.e. truncated) `lane-coords-tier2.txt` read back as
/// "NROS_TEST_COORDS is unset or empty". Both are a sibling's cleanup, not a
/// lane defect — the same nextest-process-per-test assumption as issue 1313,
/// noted as pre-existing in issue 1016's resolution and left there.
///
/// libtest names each test's thread after the test, so that name is the
/// discriminator and no call site has to pass one (which would just be a
/// copy-paste hazard). Under nextest the thread is `main` and the pid already
/// differs; under `--test-threads=1` the name is `main` too, but then the cases
/// are serial and cannot interfere.
fn tmpdir() -> PathBuf {
    let who: String = std::thread::current()
        .name()
        .unwrap_or("main")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    // `$project/tmp/` (gitignored), not /tmp — CLAUDE.md.
    let d = nros_tests::project_root().join("tmp").join(format!(
        "lane-build-covers-run-{}-{who}",
        std::process::id()
    ));
    std::fs::create_dir_all(&d).expect("create tmp dir");
    d
}

/// The two spellings of the mapping must agree, for every lane, in both
/// directions of the vocabulary.
///
/// The shell is the runtime implementation (a preflight must not compile
/// anything to answer this); `CiLane::run_scope` is the declaration that sits
/// next to the cell cover it has to stay consistent with. Nothing else binds
/// them, and an unbound pair is how `fixtures-manifest.py` and
/// `matrix_fixture_coverage.rs` came to hold two different coordinates for the
/// same fixture row.
#[test]
fn shell_build_lane_matches_the_rust_declaration() {
    use nros_tests::ci_lane::{ALL, CiLane};

    for lane in ALL {
        let token = lane.lane_token();
        let (code, out) = lane_sh(&format!("nros_lane_build_lane {token}"), None);
        assert_eq!(code, 0, "nros_lane_build_lane {token} failed:\n{out}");
        assert_eq!(
            out.trim(),
            lane.build_lane(),
            "fixture-lane.sh and CiLane::build_lane disagree about what a {token} RUN \
             needs built. They are two spellings of ONE fact; fix both."
        );
        // The token itself is part of the contract: `_NROS_LANES` must know the
        // name Rust spells the lane with, or every lookup above answers about a
        // different lane.
        let (code, out) = lane_sh(&format!("nros_lane_validate {token}"), None);
        assert_eq!(
            code, 0,
            "fixture-lane.sh does not know the lane token CiLane::lane_token \
             emits ({token}):\n{out}"
        );
    }
    // Keep the type in use so a removal of `CiLane` here fails to compile
    // rather than silently dropping the binding.
    let _: CiLane = CiLane::Tier2;

    // The module-level lanes are their own build lane, in both places by
    // construction — asserted so a future edit cannot quietly make `linux`
    // require `all` and re-price tier 1.
    for token in ["all", "linux"] {
        let (code, out) = lane_sh(&format!("nros_lane_build_lane {token}"), None);
        assert_eq!(code, 0, "nros_lane_build_lane {token} failed:\n{out}");
        assert_eq!(out.trim(), token, "{token} must be its own build lane");
    }
}

/// Issue 1758 — a lane's UNCLAIMED capabilities have the same two spellings as
/// its build lane: `nros_lane_unclaimed` (what `just ci <tier>` and `just test
/// <tier>` export) and `CiLane::unclaimed`. If they drift, the same lane
/// deselects different tests depending on which recipe ran it.
#[test]
fn shell_unclaimed_matches_the_rust_declaration() {
    use nros_tests::ci_lane::ALL;

    for lane in ALL {
        let token = lane.lane_token();
        let (code, out) = lane_sh(&format!("nros_lane_unclaimed {token}"), None);
        assert_eq!(code, 0, "nros_lane_unclaimed {token} failed:\n{out}");
        assert_eq!(
            out.trim(),
            lane.unclaimed_env_value(),
            "fixture-lane.sh and CiLane::unclaimed disagree about what a {token} run \
             does not claim. They are two spellings of ONE fact; fix both."
        );
    }
    // The module-level lanes claim everything they select but a host bridge
    // and real-time scheduling, which no lane claims (phase-497 W3, phase-162
    // W1: each needs root to grant).
    for token in ["all", "linux"] {
        let (code, out) = lane_sh(&format!("nros_lane_unclaimed {token}"), None);
        assert_eq!(code, 0, "nros_lane_unclaimed {token} failed:\n{out}");
        assert_eq!(
            out.trim(),
            "host-bridge,rt-sched",
            "{token} must claim every capability but the host bridge and rt-sched"
        );
    }
    let (code, out) = lane_sh("nros_lane_unclaimed not-a-lane", None);
    assert_ne!(code, 0, "an unknown lane must fail, got:\n{out}");
}

/// phase-500 W5 — `native` was the host lane / scope / module name until the
/// 2026-10-14 ruling, and a deprecated alias of `linux` for one cycle (W2).
/// The alias is RETIRED: every front door that once mapped it now REFUSES it,
/// naming `linux`, and a stamp written under the old name covers no run. A
/// mapping that comes back (the token resolving, rc 0) fails here.
///
/// The token is built at run time so `check-host-platform-vocabulary`
/// (check 7) does not read this test as a live use of the old lane spelling.
#[test]
fn the_retired_native_lane_is_refused_naming_linux() {
    let old = ["nat", "ive"].concat();
    let refused = |what: &str, code: i32, out: &str| {
        assert_ne!(code, 0, "{what} must REFUSE `{old}`, not map it:\n{out}");
        assert!(
            out.contains(&format!("'{old}'")) && out.contains("write 'linux'"),
            "{what} must name the replacement `linux`:\n{out}"
        );
    };
    // The lane argument (`just build-test-fixtures lane=<old>`): stripped,
    // never mapped, then refused by the validator every lane helper calls.
    let (code, out) = lane_sh(
        &format!("l=\"$(nros_lane_arg lane={old})\"; nros_lane_validate \"$l\""),
        None,
    );
    refused("nros_lane_arg | nros_lane_validate", code, &out);
    let (code, out) = lane_sh(&format!("nros_lane_build_lane {old}"), None);
    refused("nros_lane_build_lane", code, &out);
    // The scope (`just build|test|doctor <old>`) and `just setup <old>`'s arm.
    let (code, out) = lane_sh(
        &format!("source scripts/build/scope.sh; nros_scope_validate_all {old}"),
        None,
    );
    refused("nros_scope_validate_all", code, &out);
    // The nextest filter.
    let root = nros_tests::project_root();
    let lf = Command::new("bash")
        .arg("scripts/test/lane-filter.sh")
        .arg(&old)
        .current_dir(&root)
        .output()
        .expect("run lane-filter.sh");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&lf.stdout),
        String::from_utf8_lossy(&lf.stderr)
    );
    refused("lane-filter.sh", lf.status.code().unwrap_or(-1), &text);
    // A stamp written under the old name is not read as `linux`.
    let dir = tmpdir();
    let stamp = write_stamp(&dir, &old, &[]);
    let (code, out) = lane_sh(
        "nros_fixtures_stamp_require linux",
        Some(stamp.to_str().unwrap()),
    );
    assert_ne!(
        code, 0,
        "a pre-W2 `{old}` stamp must not satisfy a linux run:\n{out}"
    );
    let _ = std::fs::remove_file(&stamp);
}

/// An unknown lane must be REFUSED, not defaulted.
///
/// The two silent readings are both wrong in dangerous ways: an empty answer
/// makes the coverage check compare against a nameless file (`sort` reads stdin
/// — the preflight HANGS), and defaulting to `all` launders a requirement nobody
/// declared.
#[test]
fn an_undeclared_lane_is_refused() {
    let (code, out) = lane_sh("nros_lane_build_lane not-a-lane", None);
    assert_ne!(code, 0, "an unknown lane must fail, got:\n{out}");
}

/// **The regression, in the only form it can still take.**
///
/// Issue 0482's defect was that a `lane=tier2` build satisfied a tier-2
/// preflight while `ci-matrix` ran the WHOLE suite — preflight green, then ~231
/// STALE failures on coordinates the lane never built. 0482 closed that by
/// refusing the narrow build. phase-340 W3 closes it the other way instead, by
/// narrowing the RUN, so the narrow build is now ACCEPTED.
///
/// Which means the acceptance on its own is no longer evidence of anything: it
/// is correct only while the run really is narrowed. So this pins the two
/// together — the preflight accepts `lane=tier2`, AND tier 2 declares a
/// coordinate-scoped run whose build lane is itself. Assert only the first and
/// a future edit reverting `run_scope` to `All` would leave this test green over
/// exactly the original bug.
#[test]
fn a_tier2_build_satisfies_the_tier2_run_because_that_run_is_narrowed() {
    use nros_tests::ci_lane::{CiLane, RunScope};

    assert_eq!(
        CiLane::Tier2.run_scope(),
        RunScope::LaneCoords,
        "tier 2 must narrow its RUN to its own coordinates; if it stops doing \
         that, its build lane must go back to `all` (issue 0482) — accepting a \
         `lane=tier2` build for an unnarrowed run is the original defect"
    );
    assert_eq!(CiLane::Tier2.build_lane(), "tier2");

    let dir = tmpdir();
    let coords = lane_coords_file("tier2");
    // The stamp must carry the lane's REAL coordinates now that the preflight
    // diffs them against the run's — a hand-picked pair would fail on coverage
    // for reasons unrelated to what this test is about.
    let coord_lines = std::fs::read_to_string(&coords).expect("read tier2 coords");
    let coord_refs: Vec<&str> = coord_lines.lines().filter(|l| !l.is_empty()).collect();
    let stamp = write_stamp(&dir, "tier2", &coord_refs);
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require tier2",
        Some(stamp.to_str().unwrap()),
        &[("NROS_TEST_COORDS", coords.as_str())],
    );
    assert_eq!(
        code, 0,
        "a lane=tier2 fixture build must now satisfy the tier-2 preflight — \
         phase-340 W3 narrows the tier-2 RUN to the same coordinates, which is \
         what makes the middle rung of the ladder affordable:\n{out}"
    );
    let _ = std::fs::remove_file(&stamp);
}

/// phase-535 W8 — a merge SHARD (`NROS_LANE_MODULE`) covers its own board's
/// slice and nothing else. Its own run passes the preflight; another shard's run,
/// and the whole lane's, are refused even though the stamp says `lane=merge`.
#[test]
fn a_merge_shard_build_covers_only_its_own_shard() {
    let dir = tmpdir();
    let out = Command::new(lane_coords_bin())
        .args(["merge", "--module", "zephyr"])
        .current_dir(nros_tests::project_root())
        .output()
        .expect("run prebuilt lane-coords");
    assert!(
        out.status.success(),
        "lane-coords merge --module zephyr failed"
    );
    let body = String::from_utf8_lossy(&out.stdout).into_owned();
    let shard_coords: Vec<&str> = body.lines().filter(|l| !l.is_empty()).collect();
    assert!(
        !shard_coords.is_empty() && shard_coords.iter().all(|c| c.starts_with("zephyr,")),
        "the zephyr shard must hold zephyr coordinates only: {shard_coords:?}"
    );
    let coords_path = dir.join("merge-zephyr.txt");
    std::fs::write(&coords_path, &body).expect("write shard coords");
    let coords = coords_path.to_str().unwrap();

    let stamp = write_stamp(&dir, "merge", &shard_coords);
    let mut text = std::fs::read_to_string(&stamp).expect("read stamp");
    text.push_str("lane_module=zephyr\n");
    std::fs::write(&stamp, text).expect("write shard stamp");
    let s = stamp.to_str().unwrap();

    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require merge",
        Some(s),
        &[("NROS_TEST_COORDS", coords), ("NROS_LANE_MODULE", "zephyr")],
    );
    assert_eq!(
        code, 0,
        "a zephyr merge shard build must satisfy its own run:\n{out}"
    );

    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require merge",
        Some(s),
        &[("NROS_TEST_COORDS", coords), ("NROS_LANE_MODULE", "linux")],
    );
    assert_ne!(
        code, 0,
        "a zephyr shard build must not satisfy the linux shard:\n{out}"
    );

    let whole = lane_coords_file("merge");
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require merge",
        Some(s),
        &[("NROS_TEST_COORDS", whole.as_str())],
    );
    assert_ne!(
        code, 0,
        "a zephyr shard build must not satisfy the whole merge lane:\n{out}"
    );
    let _ = std::fs::remove_file(&stamp);
}

/// A `lane=tier1` build must still NOT satisfy a tier-2 run.
///
/// The affordability fix must not degenerate into "any stamp will do". Tier 1's
/// cover (10 of 47 coordinates) is a strict subset of tier 2's (13), so the
/// coordinate diff has to report the difference and refuse.
#[test]
fn a_narrower_lane_build_still_does_not_satisfy_a_wider_run() {
    let dir = tmpdir();
    let stamp = write_stamp(&dir, "tier1", &["linux,rust,zenoh"]);
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require tier2 < /dev/null",
        Some(stamp.to_str().unwrap()),
        // Correctly narrowed run — so this exercises the COVERAGE diff, not the
        // pairing check.
        &[("NROS_TEST_COORDS", lane_coords_file("tier2").as_str())],
    );
    assert_ne!(
        code, 0,
        "a lane=tier1 build satisfied a tier-2 run; the coverage diff has \
         stopped diffing:\n{out}"
    );
    assert!(
        out.contains("build-test-fixtures"),
        "the refusal must name the build that would fix it:\n{out}"
    );
    let _ = std::fs::remove_file(&stamp);
}

/// The other direction: a full build satisfies every lane. Without this the
/// previous test could be "passed" by refusing everything, which would make the
/// preflight unusable rather than correct.
#[test]
fn an_all_build_satisfies_every_lane() {
    let dir = tmpdir();
    let stamp = write_stamp(&dir, "all", &[]);
    for lane in ["all", "linux", "tier1", "tier2", "tier2-nightly", "merge"] {
        let (code, out) = lane_sh(
            &format!("nros_fixtures_stamp_require {lane}"),
            Some(stamp.to_str().unwrap()),
        );
        assert_eq!(
            code, 0,
            "a full fixture build must satisfy lane {lane}:\n{out}"
        );
    }
    let _ = std::fs::remove_file(&stamp);
}

/// Tier 1 keeps its saving — and since phase-395 W19 the saving is tier 1's OWN
/// coordinate cover, not the `linux` module.
///
/// # What this used to assert, and why it was wrong (issue 1314)
///
/// It was ~~`a_native_build_satisfies_the_tier1_run`~~, and its reason was "tier 1
/// narrows its run to host binaries, which is exactly what that build
/// produces". phase-395 W19 retired that premise on BOTH sides —
/// `CiLane::Tier1::run_scope()` became `LaneCoords`, `nros_lane_build_lane
/// tier1` became `tier1`, and `just ci` exports `NROS_TEST_COORDS` rather than
/// `NROS_TEST_SCOPE` — and this case was not moved with it. So it failed
/// DETERMINISTICALLY, on every invocation including nextest, and went unnoticed
/// because the target it lives in was run by no affordability lane (both halves
/// fixed in one commit; the lane half is issue 1226's shape).
///
/// The old premise is not merely obsolete, it is false by MEASUREMENT:
/// `lane-coords tier1` selects `threadx-linux,c,zenoh` and `zephyr,rust,zenoh`,
/// and the `linux` module builds neither. A `linux` build therefore has to be
/// REFUSED for a tier-1 run, which is what the second arm below asserts —
/// against the lane's own selection rather than against those two spellings, so
/// that a tier 1 which ever becomes host-only again reports "this arm is now the
/// wrong assertion" instead of passing vacuously.
///
/// What the old case was really guarding survives as the first two assertions:
/// if `run_scope` ever said tier 1 runs everything, `just ci` would start
/// demanding a tier-3 build and the ladder would collapse to one rung.
#[test]
fn a_tier1_build_satisfies_the_tier1_run_and_a_native_build_does_not() {
    use nros_tests::ci_lane::{CiLane, RunScope};

    assert_eq!(
        CiLane::Tier1.run_scope(),
        RunScope::LaneCoords,
        "tier 1 must narrow its RUN to its own coordinates; anything wider makes \
         `just ci` demand a broader build than the lane it names"
    );
    assert_eq!(
        CiLane::Tier1.build_lane(),
        "tier1",
        "tier 1 must not be re-priced to a wider build lane — that is the rung \
         everybody runs before every push"
    );

    let dir = tmpdir();

    // The saving: tier 1's own build satisfies tier 1's (narrowed) run.
    let coords = lane_coords_file("tier1");
    let coord_lines = std::fs::read_to_string(&coords).expect("read tier1 coords");
    let coord_refs: Vec<&str> = coord_lines.lines().filter(|l| !l.is_empty()).collect();
    let stamp = write_stamp(&dir, "tier1", &coord_refs);
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require tier1",
        Some(stamp.to_str().unwrap()),
        &[("NROS_TEST_COORDS", coords.as_str())],
    );
    assert_eq!(
        code, 0,
        "a lane=tier1 fixture build must satisfy the tier-1 preflight — the run \
         is narrowed to the same coordinates, which is what makes the rung \
         everybody runs before every push affordable:\n{out}"
    );

    // …and a `linux` MODULE build does not, because tier 1's cover reaches
    // past the host module. Read the reach out of the lane, never hardcode it.
    let non_host: Vec<&str> = coord_refs
        .iter()
        .copied()
        .filter(|c| !c.starts_with("linux,"))
        .collect();
    assert!(
        !non_host.is_empty(),
        "tier 1 selects only host coordinates now, so the arm below asserts the \
         wrong thing: a `linux` build WOULD cover it. Re-read \
         `nros_lane_build_lane`/`CiLane::run_scope` and restate this case rather \
         than deleting the assertion — that is how issue 1314 happened."
    );
    let native_stamp = write_stamp(&dir, "linux", &[]);
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require tier1",
        Some(native_stamp.to_str().unwrap()),
        &[("NROS_TEST_COORDS", coords.as_str())],
    );
    assert_ne!(
        code, 0,
        "a lane=linux build was accepted for a tier-1 run, but tier 1 selects \
         {non_host:?}, which the linux module does not build — the run would \
         fail 'Binary not found' on exactly those:\n{out}"
    );
    for c in &non_host {
        assert!(
            out.contains(c),
            "the refusal must NAME the coordinate that is missing ({c}), not \
             merely decline — a reader cannot act on a bare refusal:\n{out}"
        );
    }

    // A `linux` build does still satisfy a `linux` run; without this the arm
    // above could be "passed" by refusing that too.
    let (code, out) = lane_sh(
        "nros_fixtures_stamp_require linux",
        Some(native_stamp.to_str().unwrap()),
    );
    assert_eq!(
        code, 0,
        "a lane=linux build must satisfy the linux run:\n{out}"
    );

    let _ = std::fs::remove_file(&stamp);
    let _ = std::fs::remove_file(&native_stamp);
}

/// Every buildable fixture row must be REACHABLE through the coordinate filter
/// a lane build uses.
///
/// This is the other half of issue 0482 and the half that had actually rotted.
/// `rmw` is optional on `[[fixture]]`, and `fixtures-manifest.py` compared the
/// raw key against the lane's triples while `matrix_fixture_coverage.rs` applied
/// a `zenoh` default. 67 of 240 buildable rows therefore sat at the coordinate
/// `(platform, lang, None)` — a triple no `lane-coords` file can even spell — so
/// no coordinate-scoped lane selected them, and the STALENESS GATE, which runs
/// through the same filter, could not report the omission either. Tier 2
/// selected 46 rows where it should have selected 109.
///
/// The check is a round trip: hand the filter the coordinates the manifest
/// itself reports, and every row must come back. Nothing about it depends on
/// which lanes exist, so it keeps holding as the matrix moves — and it fails
/// loudly the moment a row's coordinate stops being expressible, which is the
/// only shape this defect has.
#[test]
fn every_fixture_row_is_reachable_through_the_coordinate_filter() {
    let root = nros_tests::project_root();
    let manifest = root.join("scripts/build/fixtures-manifest.py");

    let coords_out = Command::new("python3")
        .arg(&manifest)
        .arg("coords")
        .current_dir(&root)
        .output()
        .expect("run fixtures-manifest.py coords");
    assert!(
        coords_out.status.success(),
        "fixtures-manifest.py coords failed: {}",
        String::from_utf8_lossy(&coords_out.stderr)
    );
    let coords_text = String::from_utf8(coords_out.stdout).expect("utf-8");

    // Distinct coordinates, and how many `[[fixture]]` rows sit on them.
    let mut triples: BTreeSet<String> = BTreeSet::new();
    let mut plain_rows = 0usize;
    for line in coords_text.lines().filter(|l| !l.is_empty()) {
        let f: Vec<&str> = line.split('\x1f').collect();
        assert_eq!(f.len(), 9, "unexpected coords record: {line:?}");
        triples.insert(format!("{},{},{}", f[1], f[2], f[3]));
        if f[0] == "fixture" {
            plain_rows += 1;
        }
    }
    assert!(
        plain_rows > 0,
        "manifest reported no buildable fixture rows"
    );

    let dir = tmpdir();
    let coord_file = dir.join("all-coords.txt");
    let mut body = String::new();
    for t in &triples {
        body.push_str(t);
        body.push('\n');
    }
    std::fs::write(&coord_file, body).expect("write coord file");

    // Count per BUILDER, because "reachable through the coordinate filter" is a
    // question about a row's OWN build lane. phase-350 W1 gave the zephyr west
    // leaves rows, and a west row must stay invisible to the cargo/cmake lane —
    // handing one to `fixtures-build.sh` would cargo-build a Zephyr app, and to
    // the staleness probe would have it watch a `target/` nothing writes. So
    // `list` excludes them unless asked by name, and the zephyr lane asks.
    //
    // Summing the two lists keeps the invariant exactly as strong: a row
    // reachable through NEITHER still fails, which is the case issue 0482 is
    // about. What it stops asserting is that one list sees every builder.
    let list_with = |extra: &[&str]| -> usize {
        let mut cmd = Command::new("python3");
        cmd.arg(&manifest)
            .arg("list")
            .arg("--coords-from")
            .arg(&coord_file);
        for a in extra {
            cmd.arg(a);
        }
        let out = cmd
            .current_dir(&root)
            .output()
            .expect("run fixtures-manifest.py list --coords-from");
        assert!(
            out.status.success(),
            "list --coords-from {extra:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .count()
    };
    let selected = list_with(&[]) + list_with(&["--builder", "west"]);

    assert_eq!(
        selected, plain_rows,
        "the coordinate filter selected {selected} of {plain_rows} buildable \
         [[fixture]] rows when handed EVERY coordinate the manifest reports. The \
         missing rows sit at a coordinate no lane can express, so no \
         coordinate-scoped build will ever produce them and the staleness gate — \
         which uses this same filter — cannot report them missing (issue 0482)."
    );
    let _ = std::fs::remove_file(&coord_file);
}

/// A coordinate-scoped build must be REFUSED for a module-level requirement —
/// and must refuse it by failing, not by hanging.
///
/// `nros_lane_build_lane tier1` is `linux`, which has no coordinate file. The
/// coverage diff below it does `comm -23 <(sort -u "$want_file") …`; handed an
/// empty `$want_file`, `sort` reads STDIN and the preflight blocks forever. A
/// preflight that hangs is worse than one that is wrong, because nothing reports
/// it.
#[test]
fn a_coordinate_scoped_build_is_refused_for_a_module_lane() {
    let dir = tmpdir();
    let stamp = write_stamp(&dir, "tier2", &["linux,rust,zenoh"]);
    let (code, out) = lane_sh(
        // `< /dev/null` so a regression HANGS nothing: if the guard is removed,
        // `sort` gets EOF immediately and the test fails on the exit code
        // instead of blocking the suite.
        "nros_fixtures_stamp_require tier1 < /dev/null",
        Some(stamp.to_str().unwrap()),
    );
    assert_ne!(
        code, 0,
        "a coordinate-scoped build must not satisfy the module-level `linux` \
         requirement — a coordinate cover is a strict subset of a module's \
         rows:\n{out}"
    );
    let _ = std::fs::remove_file(&stamp);
}

/// **phase-340 W3's own 0482 guard.** A narrow build must be refused when the
/// RUN is not narrowed to match.
///
/// The recipes export `NROS_TEST_COORDS`, and `ci_lane::tests::
/// recipes_run_the_scope_their_lane_declares` gates that they do. But
/// `NROS_FIXTURE_LANE=tier2 just test-all` typed by hand reaches the SAME
/// acceptance with no narrowing — a narrow stamp accepted for a run that
/// resolves all 333 rows, which is issue 0482 verbatim. Gated where the
/// acceptance is granted, not only where it is configured.
#[test]
fn a_narrow_build_is_refused_when_the_run_is_not_narrowed() {
    let dir = tmpdir();
    let coords = lane_coords_file("tier2");
    let coord_lines = std::fs::read_to_string(&coords).expect("read tier2 coords");
    let coord_refs: Vec<&str> = coord_lines.lines().filter(|l| !l.is_empty()).collect();
    let stamp = write_stamp(&dir, "tier2", &coord_refs);

    // Assert the PRECONDITION, so this can never pass vacuously again: the
    // child must really see NROS_TEST_COORDS absent. Without this the test is
    // only as true as the ambient environment happens to be.
    let (pre_code, pre_out) = lane_sh(
        "if [ -n \"${NROS_TEST_COORDS:-}\" ]; then echo LEAKED; exit 9; fi; echo ABSENT",
        Some(stamp.to_str().unwrap()),
    );
    assert_eq!(
        pre_code, 0,
        "precondition: NROS_TEST_COORDS leaked into the child, so the refusal \
         below would not be testing anything:\n{pre_out}"
    );

    let (code, out) = lane_sh(
        "nros_fixtures_stamp_require tier2 < /dev/null",
        Some(stamp.to_str().unwrap()),
    );
    assert_ne!(
        code, 0,
        "a lane=tier2 stamp was accepted with NROS_TEST_COORDS unset — the run \
         would resolve every coordinate against a build of 13 of them:\n{out}"
    );
    assert!(
        out.contains("NROS_TEST_COORDS"),
        "the refusal must name the missing narrowing:\n{out}"
    );

    // A coordinate file that is not this lane's is refused too: accepting any
    // file would let the build's acceptance and the run's narrowing come from
    // two different places, which is issue 0443's shape with new names.
    let other = dir.join("wrong-coords.txt");
    std::fs::write(&other, "linux,rust,zenoh\n").expect("write coords");
    let (code, out) = lane_sh_env(
        "nros_fixtures_stamp_require tier2 < /dev/null",
        Some(stamp.to_str().unwrap()),
        &[("NROS_TEST_COORDS", other.to_str().unwrap())],
    );
    assert_ne!(code, 0, "a foreign coordinate file was accepted:\n{out}");

    // …and a full build still needs no narrowing at all, or scoping only the
    // freshness gate on top of `lane=all` would stop working.
    let full = write_stamp(&dir, "all", &[]);
    let (code, out) = lane_sh(
        "nros_fixtures_stamp_require tier2",
        Some(full.to_str().unwrap()),
    );
    assert_eq!(
        code, 0,
        "`NROS_FIXTURE_LANE=tier2` on top of a full build must still be allowed \
         — every fixture exists, so an unnarrowed run is fine:\n{out}"
    );

    let _ = std::fs::remove_file(&stamp);
    let _ = std::fs::remove_file(&other);
    let _ = std::fs::remove_file(&full);
}

/// The same property for the WEST table — issue 1016.
///
/// `every_unskippable_row_is_in_its_lane_build` below cannot see west leaves and
/// never could: `row_artifact_root` returns `""` for them (west writes into the
/// Zephyr build root, not under the row's `dir`), so `row_is_lane_skippable`
/// calls every one of them skippable and the check has nothing to compare. Their
/// skippability is real, but it is enforced somewhere else entirely — in
/// `fixtures::lane::require_west_leaf_in_lane`, by looking the leaf's BUILD-DIR
/// NAME up in `fixtures-manifest.py west-leaves`.
///
/// That lookup FAILS OPEN. A name the manifest does not model is therefore:
///
///   * never emitted by `west-leaves`, so no lane's build produces it; and
///   * never skippable by the run, because the lookup misses.
///
/// Which is exactly 0828's shape one table over, and it arrives as
/// `BuildFailed("Zephyr fixture is STALE …")` — indistinguishable from a cell
/// that ran and failed. Issue 0968 reasoned about six such cells as failures.
///
/// MEMBERSHIP, and named: for every build-dir name the run can produce, either
/// the lane BUILDS it or the manifest models it at a coordinate outside the
/// lane (so the run skips it). "Counts agree" would pass with the property
/// broken, which is the mistake 0828's first test made.
#[test]
fn every_west_leaf_the_run_can_name_is_built_or_skippable() {
    let repo = nros_tests::project_root();

    // The run's vocabulary, harvested by the gate that owns that harvest — one
    // spelling, so this test cannot drift from what `just check fast` enforces.
    let vocab = Command::new("python3")
        .arg("-c")
        .arg(
            r#"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("g", "scripts/check-west-leaf-vocabulary.py")
g = importlib.util.module_from_spec(spec); spec.loader.exec_module(g)
names = g.resolver_concrete_names()
print("\n".join(sorted(names)))
"#,
        )
        .current_dir(&repo)
        .output()
        .expect("harvest the resolver's west build-dir vocabulary");
    assert!(
        vocab.status.success(),
        "vocabulary harvest failed:\n{}",
        String::from_utf8_lossy(&vocab.stderr)
    );
    let vocab: BTreeSet<String> = String::from_utf8_lossy(&vocab.stdout)
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect();
    // A harvest that silently returned nothing would make every assertion below
    // vacuously true — the failure mode a source-scraping check has.
    assert!(
        vocab.len() >= 30,
        "harvested only {} west build-dir name(s) from the resolvers; the \
         harvest has broken and this test is checking nothing",
        vocab.len()
    );

    let west_build_names = |coords: Option<&str>| -> BTreeSet<String> {
        let mut cmd = Command::new("python3");
        cmd.arg("scripts/build/fixtures-manifest.py")
            .arg("west-leaves");
        if let Some(c) = coords {
            cmd.arg("--coords-from").arg(c);
        }
        let out = cmd.current_dir(&repo).output().expect("run west-leaves");
        assert!(
            out.status.success(),
            "west-leaves failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| nros_tests::fixtures::lane::west_leaf_column(l, "build_name"))
            .collect()
    };

    let modelled = west_build_names(None);
    assert!(
        !modelled.is_empty(),
        "the manifest models no west leaves at all — `west-leaves` has broken"
    );

    for lane in ["tier1", "tier2", "tier2-nightly", "merge"] {
        let coords = lane_coords_file(lane);
        let built = west_build_names(Some(&coords));
        let stranded: Vec<&String> = vocab
            .iter()
            .filter(|name| !built.contains(*name) && !modelled.contains(*name))
            .collect();
        assert!(
            stranded.is_empty(),
            "{lane}: {} west build-dir name(s) the run can resolve are neither \
             built by this lane nor modelled by the manifest, so \
             `require_west_leaf_in_lane` fails open on them and the run demands \
             a leaf no lane produces (issue 1016). Add the `[[fixture]] builder \
             = \"west\"` row, or delete the resolver name:\n  {}",
            stranded.len(),
            stranded
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join("\n  ")
        );
        // …and the lane must actually narrow, or the assertion above would hold
        // for the uninteresting reason that everything is built.
        assert!(
            built.len() < modelled.len(),
            "{lane}: the west lane built {} of {} leaves — it is not narrowing, \
             so this test proves nothing about skippability",
            built.len(),
            modelled.len()
        );
    }

    // …and the harvest this test and `just check fast` share must itself be
    // able to fail. A source-scraping check whose regex stopped matching prints
    // the same clean line forever — and the arm regex DID miss a mutation once
    // (an `rmw` bound of `[a-z]+` against a `"cyclonedds-a9"` arm).
    let selftest = Command::new("python3")
        .arg("scripts/check-west-leaf-vocabulary.py")
        .arg("--selftest")
        .current_dir(&repo)
        .output()
        .expect("run check-west-leaf-vocabulary.py --selftest");
    assert!(
        selftest.status.success(),
        "check-west-leaf-vocabulary.py --selftest failed — the harvest above is \
         not evidence:\n{}{}",
        String::from_utf8_lossy(&selftest.stdout),
        String::from_utf8_lossy(&selftest.stderr)
    );
}

/// A row the RUN cannot skip must be in the lane's BUILD — issue 0828.
///
/// `--coords-from <lane>` narrows the build to a lane's cell cover, on the
/// premise that the run skips anything outside it at fixture-resolution time.
/// That premise holds only for rows the resolver can ATTRIBUTE: a row whose
/// artifact root is shared by siblings is ambiguous, and `row_artifact_root`'s
/// own contract is to treat an ambiguous match as "not attributable" — fail
/// closed, never skip. Such a row runs at every lane.
///
/// Before the fix, `lane=tier2` built 114 rows and ran 142; the 28-row gap was
/// invisible on any machine carrying `lane=all` residue — green there, ~190
/// stale-fixture failures on a machine that had only ever run tier 2.
///
/// Checks MEMBERSHIP, not counts. The first version of this test asserted
/// `built >= unskippable`, which is 114 >= 28 — true with the fix reverted, so
/// it passed the mutation it existed to catch.
#[test]
fn every_unskippable_row_is_in_its_lane_build() {
    let repo = nros_tests::project_root();
    for lane in ["tier1", "tier2", "tier2-nightly", "merge"] {
        let coords = lane_coords_file(lane);
        // The whole comparison happens in the manifest's own module, so this
        // test cannot drift from the predicate it checks.
        let probe = Command::new("python3")
            .arg("-c")
            .arg(
                r#"
import importlib.util, sys, subprocess
spec = importlib.util.spec_from_file_location("fm", "scripts/build/fixtures-manifest.py")
m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)
rows = m.load("examples/fixtures.toml")
built = subprocess.run(
    [sys.executable, "scripts/build/fixtures-manifest.py", "list", "--coords-from", sys.argv[1]],
    capture_output=True, text=True, check=True).stdout
built_dirs = {l.split("\x1f")[0] for l in built.splitlines() if l.strip()}
missing = [
    (e.get("id") or e.get("dir"))
    for e in rows
    if not m.row_is_lane_skippable(e, rows) and (e.get("dir") or "").rstrip("/") not in built_dirs
]
print(len(missing))
for x in missing[:8]:
    print(x)
"#,
            )
            .arg(&coords)
            .current_dir(&repo)
            .output()
            .expect("probe the manifest");
        assert!(
            probe.status.success(),
            "{lane}: probe failed:\n{}",
            String::from_utf8_lossy(&probe.stderr)
        );
        let text = String::from_utf8_lossy(&probe.stdout);
        let mut lines = text.lines();
        let missing: usize = lines.next().unwrap_or("0").trim().parse().unwrap_or(0);
        assert_eq!(
            missing,
            0,
            "{lane}: {missing} row(s) cannot be skipped by any run yet are absent \
             from this lane's build — each will fail on staleness the lane never \
             promised (issue 0828). First few:\n  {}",
            lines.collect::<Vec<_>>().join("\n  ")
        );
    }
}

/// phase-544 W2 (issue 2273) -- the BUILD half of `ci_lane::pinned_tier2_reqs`.
/// The unit test `ci_lane::tests::tier2_selects_every_pinned_cell`
/// proves tier 2 RUNS every violation-channel cell; this proves the tier-2
/// BUILD produces each one's west leaf, read off the manifest's own
/// `west-leaves --coords-from` over the coordinates the prebuilt `lane-coords`
/// prints. A pin that selected the cell while the build omitted its leaf would
/// leave the cell to fail on a missing fixture, which is 0828's shape.
/// MEMBERSHIP per cell, keyed on the leaf's workspace and coordinate.
/// Negative control (measured): without the `pinned_tier2_reqs` arm in
/// `ci_lane::reqs_of` the Cortex-M leaf is absent and this fails.
#[test]
fn the_tier2_build_carries_every_pinned_cell_leaf() {
    use nros_tests::matrix::{CELLS, Consumer, consumer_of};
    // The one workspace the ViolationChannel consumer's cells are images of
    // (`examples/fixtures.toml`, `workspace-zephyr*-cpp-violation`).
    const VIOLATION_WS: &str = "examples/workspaces/violation-cpp";
    let repo = nros_tests::project_root();
    let pinned: Vec<_> = CELLS
        .iter()
        .filter(|c| consumer_of(c) == Some(Consumer::ViolationChannel))
        .collect();
    assert!(
        !pinned.is_empty(),
        "matrix::CELLS has no ViolationChannel cell -- this test checks nothing"
    );
    let coords = lane_coords_file("tier2");
    let out = Command::new("python3")
        .args([
            "scripts/build/fixtures-manifest.py",
            "west-leaves",
            "--coords-from",
        ])
        .arg(&coords)
        .current_dir(&repo)
        .output()
        .expect("run west-leaves");
    assert!(
        out.status.success(),
        "west-leaves failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // (src dir, coordinate) of every leaf the tier-2 build produces.
    let built: BTreeSet<(String, String)> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .map(|l| {
            (
                nros_tests::fixtures::lane::west_leaf_column(l, "dir"),
                nros_tests::fixtures::lane::west_leaf_column(l, "coord"),
            )
        })
        .collect();
    for c in pinned {
        let lang = format!("{:?}", c.lang).to_lowercase();
        let rmw = format!("{:?}", c.rmw).to_lowercase();
        for p in c.platform.fixture_tokens() {
            let coord = format!("{p},{lang},{rmw}");
            assert!(
                built.contains(&(VIOLATION_WS.to_string(), coord.clone())),
                "pinned tier-2 cell {c:?}: the tier-2 build has no {VIOLATION_WS} \
                 west leaf at {coord}, so the run selects a cell whose fixture no \
                 tier-2 build produces"
            );
        }
    }
}

/// phase-535 W10 (issue 2475 defect 4) — a lane's NARROWED codegen covers its
/// fixture build. `_codegen <lane>` generates only the codegen units
/// `scripts/lib/codegen_scope.py` selects for the lane; a unit it skipped that
/// a built row needs is a fresh-runner build failure the developer host (with
/// every unit's `generated/` lying around) never sees.
///
/// The comparison lives in `scripts/check-codegen-scope-covers-lane.py`, which
/// enumerates the build through the build's OWN commands rather than through
/// the selection it checks, and also follows `path =` deps into another unit's
/// output. Every coordinate lane, whole and as each merge-board shard.
/// MEMBERSHIP, mutation-tested: its `--self-test` drops a needed unit from a
/// real selection and must report it.
#[test]
fn every_lane_codegen_scope_covers_its_fixture_build() {
    let repo = nros_tests::project_root();
    let check = "scripts/check-codegen-scope-covers-lane.py";
    let shard = |lane: &str, module: Option<&str>| -> String {
        let mut cmd = Command::new(lane_coords_bin());
        cmd.arg(lane).current_dir(&repo);
        if let Some(m) = module {
            cmd.args(["--module", m]);
        }
        let out = cmd.output().expect("run prebuilt lane-coords");
        assert!(
            out.status.success(),
            "lane-coords {lane} {module:?} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        let path = tmpdir().join(format!("codegen-{lane}-{}.txt", module.unwrap_or("all")));
        std::fs::write(&path, &out.stdout).expect("write coords");
        path.display().to_string()
    };
    let mut cases: Vec<(String, Option<&str>)> = ["tier1", "tier2", "tier2-nightly", "merge"]
        .iter()
        .map(|l| (l.to_string(), None))
        .collect();
    for lane in ["tier1", "merge"] {
        for m in ["linux", "threadx_linux", "zephyr"] {
            cases.push((lane.to_string(), Some(m)));
        }
    }
    for (lane, module) in &cases {
        let coords = shard(lane, *module);
        let out = Command::new("python3")
            .arg(check)
            .arg(&coords)
            .current_dir(&repo)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run the codegen-scope coverage check");
        assert!(
            out.status.success(),
            "{lane} {module:?}: the lane's codegen scope misses part of its fixture \
             build:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let coords = shard("merge", Some("zephyr"));
    let out = Command::new("python3")
        .args([check, "--self-test"])
        .arg(&coords)
        .current_dir(&repo)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the coverage self-test");
    assert!(
        out.status.success(),
        "the coverage check cannot fail (its mutation went unreported):\n{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Issue 2510 — a lane BUILDS exactly the compile-check rows its RUN reads.
///
/// `build-compile-check-fixtures` narrows by a row's stated `platform`
/// (`fixtures-manifest.py list-compile-checks --coords-from`), and
/// `require_compile_check` deselects a consumer by the same field through the
/// run's own platform predicate (`lane::platforms_selected`). Two
/// implementations of one question, so this compares their answers row by
/// row, in BOTH directions, for every coordinate lane, whole and per merge
/// shard: a row the run reads but the build omits is a missing stamp; a row
/// the build makes but no run reads is a shard paying for another board.
/// MEMBERSHIP, never counts.
#[test]
fn every_lane_builds_exactly_the_compile_check_rows_its_run_reads() {
    let repo = nros_tests::project_root();
    // Issue 2548 — every row has a platform now (`compile_check_platform`:
    // stated, else `zephyr` for a west row, else `linux`), read through the
    // subcommand the resolver reads. The RUN side below asks the Rust lane
    // predicate (`platforms_selected`); the BUILD side asks the manifest's
    // `--coords-from`. Two implementations of one question, compared.
    let listed = Command::new("python3")
        .args([
            "scripts/build/fixtures-manifest.py",
            "compile-check-platforms",
        ])
        .current_dir(&repo)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run compile-check-platforms");
    assert!(listed.status.success(), "compile-check-platforms failed");
    let rows: Vec<(String, Option<String>)> = String::from_utf8_lossy(&listed.stdout)
        .lines()
        .filter_map(|l| l.split_once('\t'))
        .map(|(id, p)| (id.to_string(), Some(p.to_string())))
        .collect();
    for want in ["freertos", "linux", "zephyr"] {
        assert!(
            rows.iter().any(|(_, p)| p.as_deref() == Some(want)),
            "no compile-check row is built for `{want}`, so this test compares less than it claims"
        );
    }

    let mut cases: Vec<(String, Option<&str>)> = ["tier1", "tier2", "tier2-nightly", "merge"]
        .iter()
        .map(|l| (l.to_string(), None))
        .collect();
    for lane in ["tier1", "merge"] {
        for m in ["linux", "threadx_linux", "zephyr"] {
            cases.push((lane.to_string(), Some(m)));
        }
    }
    for (lane, module) in &cases {
        let mut cmd = Command::new(lane_coords_bin());
        cmd.arg(lane).current_dir(&repo);
        if let Some(m) = module {
            cmd.args(["--module", m]);
        }
        let out = cmd.output().expect("run prebuilt lane-coords");
        assert!(out.status.success(), "lane-coords {lane} {module:?} failed");
        let text = String::from_utf8(out.stdout).expect("utf-8 coords");
        let coords: BTreeSet<nros_tests::fixtures::lane::Coord> = text
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                let p: Vec<&str> = l.trim().split(',').collect();
                (p[0].to_string(), p[1].to_string(), p[2].to_string())
            })
            .collect();
        let path = tmpdir().join(format!("cc-{lane}-{}.txt", module.unwrap_or("all")));
        std::fs::write(&path, &text).expect("write coords");

        let listed = Command::new("python3")
            .args([
                "scripts/build/fixtures-manifest.py",
                "list-compile-checks",
                "--coords-from",
            ])
            .arg(&path)
            .current_dir(&repo)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run list-compile-checks");
        assert!(
            listed.status.success(),
            "list-compile-checks failed for {lane} {module:?}"
        );
        let built: BTreeSet<String> = String::from_utf8_lossy(&listed.stdout)
            .lines()
            .filter_map(|l| l.split('\x1f').next())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect();

        for (id, platform) in &rows {
            let read = match platform {
                None => true,
                Some(tok) => {
                    let p = nros_tests::matrix::PlatformId::from_fixture_token(tok)
                        .unwrap_or_else(|| panic!("row {id}: platform {tok} names no PlatformId"));
                    nros_tests::fixtures::lane::platforms_selected(&[p], &coords)
                }
            };
            assert_eq!(
                read,
                built.contains(id),
                "{lane} {module:?}: compile-check row `{id}` (platform {platform:?}) is \
                 {} by the run but {} by the build",
                if read { "read" } else { "skipped" },
                if built.contains(id) {
                    "built"
                } else {
                    "omitted"
                },
            );
        }
    }
}

/// Issue 2510 — the compile-check stage RECEIVES the lane's coordinates.
///
/// `every_lane_builds_exactly_the_compile_check_rows_its_run_reads` binds the
/// manifest predicate, and it was green while the hosted threadx shard still
/// built both FreeRTOS rows (merge-runtime run 43534848324): `build-test-
/// fixtures` calls `build-compile-check-fixtures` from its own body, and only
/// `build-test-fixtures-leaves` exported `NROS_FIXTURE_COORDS`. So this pins
/// the wiring: in `build-test-fixtures`' body, `nros_fixture_coords_export`
/// runs before the compile-check stage is invoked.
#[test]
fn build_test_fixtures_exports_the_lane_coordinates_before_compile_checks() {
    let justfile = std::fs::read_to_string(nros_tests::project_root().join("justfile"))
        .expect("read justfile");
    let start = justfile
        .lines()
        .position(|l| l.starts_with("build-test-fixtures lane="))
        .expect("the `build-test-fixtures` recipe");
    let body: Vec<&str> = justfile
        .lines()
        .skip(start + 1)
        .take_while(|l| l.is_empty() || l.starts_with(' ') || l.starts_with('\t'))
        .collect();
    let call = body
        .iter()
        .position(|l| l.trim() == "just build-compile-check-fixtures")
        .expect("`build-test-fixtures` invokes `just build-compile-check-fixtures`");
    let export = body
        .iter()
        .position(|l| l.trim().starts_with("nros_fixture_coords_export "));
    assert!(
        export.is_some_and(|e| e < call),
        "`build-test-fixtures` runs the compile-check stage without first calling \
         `nros_fixture_coords_export \"{{{{lane}}}}\"`, so the stage builds every row \
         whatever the lane (merge-runtime run 43534848324)"
    );
}

/// Issue 2548 — for every coordinate lane, whole and per merge shard, the
/// fixture rows the BUILD produces are exactly the rows the RUN requires, in
/// both directions.
///
/// The run requires what `check-fixtures-stale.sh` asks for under
/// `NROS_FIXTURE_SCOPE=coords`: `list` / `list-workspaces --coords-from`, every
/// platform. The build produces what each module it schedules lists for its
/// OWN platforms under the same coordinates, the modules being
/// `nros_lane_modules`: `lane-coords --modules`, or `--shard-modules` for a
/// shard. A merge shard used to schedule its own module alone, so the threadx
/// shard's run required the Linux C observer (`workspace-c-native-robot2`,
/// which SERVES `threadx-linux,c,zenoh`) and no module built it
/// (merge-runtime run 43551581652). MEMBERSHIP, never counts.
#[test]
fn every_lane_and_shard_builds_exactly_the_fixture_rows_its_run_requires() {
    let repo = nros_tests::project_root();
    // The shell side delegates a shard's module set to `--shard-modules`; the
    // comparison below exercises that answer, so pin the delegation too.
    let lane_sh_src = std::fs::read_to_string(repo.join("scripts/build/fixture-lane.sh"))
        .expect("read fixture-lane.sh");
    assert!(
        lane_sh_src.contains("--shard-modules \"$NROS_LANE_MODULE\""),
        "nros_lane_modules no longer asks `lane-coords --shard-modules` for a shard's modules"
    );

    let fm = |args: &[&str]| -> BTreeSet<String> {
        let out = Command::new("python3")
            .arg("scripts/build/fixtures-manifest.py")
            .args(args)
            .current_dir(&repo)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run fixtures-manifest.py");
        assert!(out.status.success(), "fixtures-manifest.py {args:?} failed");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split('\x1f').next())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let lane_coords = |args: &[&str]| -> String {
        let out = Command::new(lane_coords_bin())
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("run prebuilt lane-coords");
        assert!(out.status.success(), "lane-coords {args:?} failed");
        String::from_utf8(out.stdout).expect("utf-8")
    };

    let mut cases: Vec<(&str, Option<&str>)> = ["tier1", "tier2", "tier2-nightly", "merge"]
        .iter()
        .map(|l| (*l, None))
        .collect();
    for lane in ["tier1", "merge"] {
        for m in ["linux", "threadx_linux", "zephyr"] {
            cases.push((lane, Some(m)));
        }
    }
    for (lane, module) in cases {
        let mut cargs = vec![lane];
        if let Some(m) = module {
            cargs.extend(["--module", m]);
        }
        let coords = lane_coords(&cargs);
        let path = tmpdir().join(format!("rows-{lane}-{}.txt", module.unwrap_or("all")));
        std::fs::write(&path, &coords).expect("write coords");
        let p = path.to_str().expect("utf-8 path");

        let mut required = fm(&["list", "--coords-from", p]);
        required.extend(fm(&["list-workspaces", "--coords-from", p]));

        let modules = match module {
            Some(m) => lane_coords(&[lane, "--shard-modules", m]),
            None => lane_coords(&[lane, "--modules"]),
        };
        let mut built = BTreeSet::new();
        for m in modules.lines().filter(|l| !l.is_empty()) {
            for platform in nros_tests::matrix::PlatformId::ALL
                .iter()
                .filter(|p| p.just_module() == m)
            {
                for token in platform.fixture_tokens() {
                    built.extend(fm(&["list", "--platform", token, "--coords-from", p]));
                    built.extend(fm(&[
                        "list-workspaces",
                        "--platform",
                        token,
                        "--coords-from",
                        p,
                    ]));
                }
            }
        }
        let missing: Vec<_> = required.difference(&built).collect();
        let extra: Vec<_> = built.difference(&required).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "{lane} {module:?}: the run requires rows no scheduled module builds: \
             {missing:?}; built rows the run never requires: {extra:?} \
             (modules: {})",
            modules.split_whitespace().collect::<Vec<_>>().join(" ")
        );
    }
}

/// Re-cut 6 (nightly 46395483893) — for every PLATFORM scope and every board
/// slice of one, the fixture rows the BUILD produces are exactly the rows the
/// RUN requires, in both directions. The lane test above holds the tier lanes
/// and the merge shards to this; a platform scope (`just build|test
/// <platform>`, and the nightly's per-board job) built its own module alone,
/// so once its run reached every consumer of its cells (issue 2997) it
/// required Linux peers that serve those cells (`int32-sink`,
/// `lifecycle-driver`, `linux_robot2`) and no build produced them.
///
/// The run requires `list` / `list-workspaces --strict-coords --coords-from`
/// the scope's file (every platform, `serves` included). STRICT because a
/// platform scope's consumers check their coordinate before they resolve
/// anything (issue 1758), so another platform's unattributable row (issue
/// 0828's fail-closed exemption, a lane staleness rule) is not in its run:
/// without it the `linux` scope "required" 123 RTOS rows it never resolves. The build produces, for each module
/// `lane-coords --scope <m> [--board <b>] --modules` names, that module's own
/// platforms' rows under the same file. The shell side must reach that answer
/// through `nros_scope_build_peers`, so its three callers are pinned too.
#[test]
fn every_platform_scope_and_board_builds_exactly_the_fixture_rows_its_run_requires() {
    let repo = nros_tests::project_root();
    let read = |rel: &str| std::fs::read_to_string(repo.join(rel)).expect(rel);
    let lane_sh = read("scripts/build/fixture-lane.sh");
    assert!(
        lane_sh.contains("NROS_FIXTURE_COORDS=\"$coords\" just \"$m\" build-fixtures")
            && lane_sh.contains("args+=(--modules)"),
        "nros_scope_build_peers no longer builds `lane-coords --scope … --modules`' \
         modules under the scope's coordinate file"
    );
    let justfile = read("justfile");
    for recipe in ["\n_build-scope tok", "\n_test-scope tok"] {
        let body: String = justfile
            .split(recipe)
            .nth(1)
            .unwrap_or_else(|| panic!("justfile has no `{recipe}` recipe"))
            .lines()
            .skip(1)
            .take_while(|l| l.is_empty() || l.starts_with(' '))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            body.contains("nros_scope_build_peers \"$tok\""),
            "`{recipe}` builds a platform scope without `nros_scope_build_peers`, so its \
             run's serving peers are built by nothing"
        );
    }
    let nightly = read(".github/workflows/nightly.yml");
    assert!(
        nightly.contains("nros_scope_build_peers \"$1\""),
        "the nightly per-board Build step no longer builds the board's serving peers \
         through `nros_scope_build_peers`"
    );

    let fm = |args: &[&str]| -> BTreeSet<String> {
        let out = Command::new("python3")
            .arg("scripts/build/fixtures-manifest.py")
            .args(args)
            .current_dir(&repo)
            .stdin(std::process::Stdio::null())
            .output()
            .expect("run fixtures-manifest.py");
        assert!(out.status.success(), "fixtures-manifest.py {args:?} failed");
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter_map(|l| l.split('\x1f').next())
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    };
    // `None` when lane-coords refuses (a module or board that owns no row).
    let lane_coords = |args: &[&str]| -> Option<String> {
        let out = Command::new(lane_coords_bin())
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("run prebuilt lane-coords");
        match out.status.code() {
            Some(0) => Some(String::from_utf8(out.stdout).expect("utf-8")),
            Some(1) => None,
            _ => panic!(
                "lane-coords {args:?} failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ),
        }
    };

    let mut cases: Vec<(&str, Option<String>)> = Vec::new();
    for p in nros_tests::matrix::PlatformId::ALL {
        let m = p.just_module();
        if !cases.iter().any(|(c, b)| *c == m && b.is_none()) {
            cases.push((m, None));
        }
        cases.push((m, Some(format!("{p:?}"))));
    }
    let mut checked = 0;
    for (module, board) in cases {
        let mut sargs = vec!["--scope", module];
        if let Some(b) = board.as_deref() {
            sargs.extend(["--board", b]);
        }
        let Some(coords) = lane_coords(&sargs) else {
            continue;
        };
        let path = tmpdir().join(format!(
            "scope-rows-{module}-{}.txt",
            board.as_deref().unwrap_or("all")
        ));
        std::fs::write(&path, &coords).expect("write coords");
        let p = path.to_str().expect("utf-8 path");

        let mut required = fm(&["list", "--strict-coords", "--coords-from", p]);
        required.extend(fm(&[
            "list-workspaces",
            "--strict-coords",
            "--coords-from",
            p,
        ]));

        let mut margs = sargs.clone();
        margs.push("--modules");
        let modules = lane_coords(&margs).expect("a scope with rows names its modules");
        let mut built = BTreeSet::new();
        for m in modules.lines().filter(|l| !l.is_empty()) {
            for platform in nros_tests::matrix::PlatformId::ALL
                .iter()
                .filter(|p| p.just_module() == m)
            {
                for token in platform.fixture_tokens() {
                    built.extend(fm(&[
                        "list",
                        "--platform",
                        token,
                        "--strict-coords",
                        "--coords-from",
                        p,
                    ]));
                    built.extend(fm(&[
                        "list-workspaces",
                        "--platform",
                        token,
                        "--strict-coords",
                        "--coords-from",
                        p,
                    ]));
                }
            }
        }
        let missing: Vec<_> = required.difference(&built).collect();
        let extra: Vec<_> = built.difference(&required).collect();
        assert!(
            missing.is_empty() && extra.is_empty(),
            "scope {module} {board:?}: the run requires rows no scheduled module builds: \
             {missing:?}; built rows the run never requires: {extra:?} (modules: {})",
            modules.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        checked += 1;
    }
    assert!(
        checked > 0,
        "no platform scope had rows: the check compared nothing"
    );
}

/// Issue 2548 — every resolver of a compile-check fixture asks the row
/// predicate before it reads the fixture.
///
/// The build and the staleness probe omit a compile-check row whose platform
/// the lane does not hold (`compile_check_platform`). A resolver that reads the
/// row's directory without asking `require_compile_check_row_in_lane` reports
/// that omission as a missing in-lane fixture: `require_cmake_fixture` did, and
/// the tier-1 `threadx_linux` merge shard failed 9 Linux cmake-template tests
/// on it. Source scan: each `pub fn require_*` in the resolver module whose
/// body names a compile-check build root must call the predicate.
#[test]
fn every_compile_check_resolver_asks_the_row_predicate() {
    let path =
        nros_tests::project_root().join("packages/testing/nros-tests/src/fixtures/binaries/mod.rs");
    let src = std::fs::read_to_string(&path).expect("read the resolver module");
    let offenders = compile_check_resolvers_missing_predicate(&src);
    assert!(
        offenders.is_empty(),
        "{} reads a compile-check fixture without asking \
         `require_compile_check_row_in_lane` first, so a lane that omits the \
         row reads its absence as a failure: {offenders:?}",
        path.display()
    );
    // Negative control: the scan sees a resolver that drops the call.
    let mutated = src.replacen(
        "    require_compile_check_row_in_lane(id);\n    let dir = build_dir(crate::kind::CMAKE_FIXTURES",
        "    let dir = build_dir(crate::kind::CMAKE_FIXTURES",
        1,
    );
    assert_ne!(
        mutated, src,
        "the mutation must apply to require_cmake_fixture"
    );
    assert_eq!(
        compile_check_resolvers_missing_predicate(&mutated),
        vec!["require_cmake_fixture".to_string()],
        "the scan missed a resolver with the predicate removed"
    );
}

fn compile_check_resolvers_missing_predicate(src: &str) -> Vec<String> {
    const ROOTS: [&str; 3] = [
        "kind::COMPILE_CHECK, &[id",
        "kind::CMAKE_FIXTURES, &[id",
        "kind::WEST_FIXTURES, &[",
    ];
    let mut out = Vec::new();
    let mut rest = src;
    while let Some(at) = rest.find("\npub fn require_") {
        let after = &rest[at + 1..];
        let name: String = after["pub fn ".len()..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect();
        // The body: from the first `{` to its matching `}`.
        let open = after.find('{').expect("fn body");
        let mut depth = 0usize;
        let mut end = open;
        for (i, c) in after[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &after[open..end];
        if ROOTS.iter().any(|r| body.contains(r))
            && !body.contains("require_compile_check_row_in_lane(")
        {
            out.push(name);
        }
        rest = &after[end..];
    }
    out
}
