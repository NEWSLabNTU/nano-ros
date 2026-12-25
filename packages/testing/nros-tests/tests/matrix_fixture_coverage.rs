//! RFC-0051 / phase-295 W1.c — matrix ⊆⊇ fixtures.toml cross-check.
//!
//! Forward (ASSERTED): every `Tier::Runtime` cell of the declared matrix
//! whose platform bakes fixtures has at least one matching
//! `[[fixture]]` / `[[workspace_fixture]]` row in `examples/fixtures.toml`
//! for its (platform, lang, rmw) coordinate — a Runtime cell nothing
//! builds is a lie in the table.
//!
//! Reverse (ASSERTED since phase-295 W3-end; this header said "REPORTED,
//! flips to an assert at W3-end" for long enough to contradict the test's
//! own doc-comment ten lines down): every fixture row's (platform, lang,
//! rmw) maps onto SOME cell coordinate — rows outside the matrix are
//! either debt the table must model or orphans to delete.
//!
//! The reverse direction is the half that pays: a cell that does not exist
//! cannot be missing a fixture, so the FORWARD assert stays green through
//! exactly the defect the reverse one catches (issue 1226).
//!
//! Sibling of `examples_fixture_coverage.rs` (which checks example DIRS
//! have fixture rows); this file checks the MATRIX against the rows.

use std::collections::{BTreeMap, BTreeSet};

use nros_tests::{
    interop::{self, NO_TEST},
    matrix::{CELLS, Kind, Lang, PlatformId, Rmw, TestCell, Tier},
};

/// fixtures.toml `platform` strings → matrix platform.
///
/// Delegates to the SSoT on `PlatformId` (phase-318 W4.d). It used to be spelled
/// out here, and `ci_lane::coords` then grew a second, disagreeing copy of the
/// forward direction — the esp32 bare-metal token attributed to `QemuBaremetal`
/// rather than ~~`Esp32Qemu`~~. One home, two directions, a round-trip test.
fn platform_from_str(s: &str) -> Option<PlatformId> {
    PlatformId::from_fixture_token(s)
}

fn lang_from_str(s: &str) -> Option<Lang> {
    Some(match s {
        "rust" => Lang::Rust,
        "c" => Lang::C,
        "cpp" => Lang::Cpp,
        "mixed" => Lang::Mixed,
        _ => return None,
    })
}

fn rmw_from_str(s: &str) -> Option<Rmw> {
    Some(match s {
        "zenoh" => Rmw::Zenoh,
        "cyclonedds" => Rmw::Cyclonedds,
        "xrce" => Rmw::Xrce,
        "local" => Rmw::Local,
        _ => return None,
    })
}

/// (platform_idx, lang_idx, rmw_idx, is_workspace) coordinate key.
type Coord = (u16, u16, u16, bool);

/// What a coordinate was built from: how to SAY it, and which rows produced it.
///
/// Indices are what the cell keys compare by, and they are unreadable in a
/// failure. Issue 1226's report was four integers, `[(1, 2, 1, true)]`, and
/// naming them cost a hand-decode against three index tables in `matrix.rs`
/// before anyone could tell which fixture row was orphaned — on a red sitting in
/// the lane every contributor runs before every push, i.e. paid by each of them
/// in turn. The names and the row ids are free here; only the comparison needs
/// indices.
#[derive(Default)]
struct CoordRows {
    /// `ZephyrNativeSim, Cpp, Cyclonedds, Workspace` — the cell you would write.
    label: String,
    /// `fixtures.toml` row ids (or dirs, for a row with no id) at this coordinate.
    rows: BTreeSet<String>,
}

/// Coordinates present in fixtures.toml + rows whose strings didn't map.
///
/// # Why this shells out instead of parsing the TOML (issue 0482)
///
/// A row's coordinate is `(platform, lang, rmw)`, `rmw` is optional, and this
/// function used to resolve the omission itself:
/// `get("rmw").unwrap_or("zenoh")`, commented "fixtures.toml convention". The
/// LANE side — `fixtures-manifest.py::matches_filters`, which every
/// coordinate-scoped fixture build and the whole staleness gate go through —
/// compared a bare `None` instead. So the two sides of the same question had two
/// answers: this gate reported 67 rows modeled and green while no lane could
/// select any of them. `just build-test-fixtures lane=tier2` produced a stamp
/// the preflight accepted and a `just ci-matrix` that mass-failed STALE on
/// fixtures its own lane had never built.
///
/// The fix is not to copy the default into the second reader — that is the
/// second spelling CLAUDE.md's fix-the-class rule forbids. `row_coord()` in
/// `fixtures-manifest.py` is now the ONE computation and `coords` exports it, so
/// this gate audits the coordinates the BUILD actually uses. If they ever part
/// company again there is nowhere for the disagreement to live.
///
/// One deliberate consequence: `coords` omits `skip_build` rows, which the old
/// in-Rust parser counted. That is the point — a coordinate no build produces
/// cannot satisfy `every_runtime_cell_has_a_fixture_row`, which claims the cell
/// is BUILT. (There are none today; the semantics matter for the next one.)
///
/// phase-531 W6 — a witness migrated in place (`examples/<plat>/<lang>/talker`
/// as a one-node workspace) is the second such shape; both are answered by
/// `workspace_image::workspace_row_models_example_cell`, keyed on the row's
/// directory so a linux witness (no `west_role`) is recognised as well.
fn models_example_cell(dir: &str, id: &str) -> bool {
    use nros_tests::fixtures::{baked_locator::row_str, workspace_image};
    if workspace_image::is_witness_workspace(dir) {
        return true;
    }
    match (row_str(id, "bringup"), row_str(id, "image")) {
        (Some(bringup), Some(image)) => {
            workspace_image::workspace_row_models_example_cell(dir, &bringup, &image)
        }
        _ => false,
    }
}

fn fixture_coords() -> (BTreeMap<Coord, CoordRows>, Vec<String>) {
    let root = nros_tests::project_root();
    let out = std::process::Command::new("python3")
        .arg(root.join("scripts/build/fixtures-manifest.py"))
        .arg("coords")
        .current_dir(&root)
        .output()
        .expect("run fixtures-manifest.py coords");
    assert!(
        out.status.success(),
        "fixtures-manifest.py coords failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).expect("coords output is utf-8");

    let mut coords: BTreeMap<Coord, CoordRows> = BTreeMap::new();
    let mut unmapped = Vec::new();
    for line in stdout.lines().filter(|l| !l.is_empty()) {
        // <kind>\x1f<platform>\x1f<lang>\x1f<rmw>\x1f<dir>\x1f<id>\x1f<artifact_root>\x1f<builder>\x1f<serves>
        // (`artifact_root` is phase-340 W3's other run-narrowing column; this
        // gate does not read it, but the length assert pins the SHAPE so a
        // column added or dropped fails here rather than silently shifting
        // `dir`. `id` IS read now — it is what names the offending row in a
        // failure instead of leaving four integers to decode.)
        let f: Vec<&str> = line.split('\x1f').collect();
        assert_eq!(
            f.len(),
            9,
            "unexpected `coords` record shape (expected 9 \\x1f-separated fields): {line:?}"
        );
        let (table, p, l, r, dir, id) = (f[0], f[1], f[2], f[3], f[4], f[5]);
        // phase-535 W4 (RFC-0122 D1) — a pair IMAGE row (and, since
        // phase-531 W6, a witness migrated in place) models its Example
        // cell, not a Workspace one: the example pairs live in the language
        // workspaces now, and `workspace_image::parse_image` is the one place
        // that recognises them. Without this a Cyclone pair image on a board
        // with no Cyclone Workspace cell (threadx-linux) reads as an orphan.
        let is_ws = table == "workspace_fixture" && !models_example_cell(dir, id);
        match (platform_from_str(p), lang_from_str(l), rmw_from_str(r)) {
            (Some(p), Some(l), Some(r)) => {
                let kind = if is_ws { "Workspace" } else { "Example" };
                let e = coords
                    .entry((p.index(), l.port_index(), r.index(), is_ws))
                    .or_default();
                e.label = format!("{p:?}, {l:?}, {r:?}, {kind}");
                // A row without an `id` is named by its dir — the manifest
                // allows either, and an empty string names nothing.
                e.rows.insert(if id.is_empty() {
                    dir.to_string()
                } else {
                    id.to_string()
                });
            }
            // Unlike the old parser, a row with an unreadable platform/lang is
            // REPORTED rather than skipped: `continue`-ing past it is how a row
            // with no coordinate stayed invisible to this gate as well as to
            // every lane.
            _ => unmapped.push(format!("{table}: platform={p} lang={l} rmw={r} dir={dir}")),
        }
    }
    (coords, unmapped)
}

/// Forward: every baked Runtime cell has a fixture row at its coordinate.
#[test]
fn every_runtime_cell_has_a_fixture_row() {
    let (coords, _) = fixture_coords();
    let mut missing = Vec::new();
    for c in CELLS {
        if !matches!(c.tier, Tier::Runtime) {
            continue;
        }
        // Cells built OUTSIDE fixtures.toml — each exemption names its
        // real build channel (the W4 goal is shrinking this list by
        // folding the lanes into fixtures.toml or a sibling manifest):
        // - Native: `just build-test-fixtures` native family + ephemeral
        //   isolation.
        // - Interop/Bridge cells are NO LONGER in `matrix::CELLS` (issue 0352 /
        //   phase-324): they live in `interop::CELLS` and are gated by
        //   `interop_bindings_*` below, not by a fixtures.toml coordinate.
        // - ZephyrNativeSim examples + non-rust workspaces: the west
        //   leaves lane (scripts/build/zephyr-fixture-leaves.sh — its own
        //   staleness sig, fixtures.toml `skip_probe` note).
        // - NuttxRiscv examples: `just nuttx build-riscv-*` recipes.
        // - ThreadxRiscv64 cyclone: `just threadx_riscv64 build-fixtures`
        //   deploy-overlay lane (#214).
        // phase-337 W2.e — `ZephyrQemuCortexM` joins with NO kind qualifier: it
        // has only Example cells and every one of them is a west build, so the
        // native_sim split (examples + non-rust workspaces) has nothing to
        // distinguish here. Adds zero `fixtures.toml` rows.
        let west_lane_zephyr = matches!(c.platform, PlatformId::ZephyrQemuCortexM)
            || (matches!(c.platform, PlatformId::ZephyrNativeSim)
                && (matches!(c.kind, Kind::Example)
                    || (matches!(c.kind, Kind::Workspace) && !matches!(c.lang, Lang::Rust))));
        // - A platform with its own lane (`PlatformId::own_lane`, phase-542 W5):
        //   PX4, whose SITL tree is built by `just px4 build-sitl-example` inside
        //   the hosted `px4-sitl` job. No tier lane selects its coordinate, so
        //   no manifest build is asked to produce it.
        if matches!(c.platform, PlatformId::Linux)
            || c.platform.own_lane().is_some()
            || west_lane_zephyr
            || (matches!(c.platform, PlatformId::NuttxRiscv) && matches!(c.kind, Kind::Example))
            || (matches!(c.platform, PlatformId::ThreadxRiscv64)
                && matches!(c.rmw, Rmw::Cyclonedds))
        {
            continue;
        }
        let is_ws = matches!(c.kind, Kind::Workspace);
        let key = (
            c.platform.index(),
            c.lang.port_index(),
            c.rmw.index(),
            is_ws,
        );
        if !coords.contains_key(&key) {
            missing.push(format!("{c:?}"));
        }
    }
    assert!(
        missing.is_empty(),
        "Runtime cells with NO fixtures.toml row at their (platform, lang, rmw) \
         coordinate — either the table lies or the fixture is missing:\n{}",
        missing.join("\n")
    );
}

/// Reverse (ASSERTED since W3-end): every fixture coordinate maps onto a
/// matrix cell — an unmodeled row is either debt the table must model or
/// an orphan to delete.
#[test]
fn fixture_rows_all_modeled_by_matrix() {
    let (coords, unmapped) = fixture_coords();
    let cell_keys: BTreeSet<_> = CELLS
        .iter()
        .map(|c| {
            (
                c.platform.index(),
                c.lang.port_index(),
                c.rmw.index(),
                matches!(c.kind, Kind::Workspace),
            )
        })
        .collect();
    // Named, not indexed. This message used to be four integers per orphan, and
    // issue 1226 spent a three-column table decoding ONE of them against the
    // index tables in `matrix.rs` before it could say which row was orphaned.
    // The reader of this failure is whoever ran the push lane next, usually on
    // somebody else's change; give them the cell to write and the row that wants
    // it.
    let orphans: Vec<String> = coords
        .iter()
        .filter(|(k, _)| !cell_keys.contains(*k))
        .map(|(_, v)| {
            format!(
                "  cell({}, …)  <- fixtures.toml row(s): {:?}",
                v.label, v.rows
            )
        })
        .collect();
    assert!(
        orphans.is_empty() && unmapped.is_empty(),
        "fixtures.toml coordinates outside the matrix — model them in \
         `matrix::CELLS` or delete the rows:\n{}\nunmapped rows: {unmapped:?}",
        orphans.join("\n")
    );
}

/// `PlatformId::fixture_tokens` and `PlatformId::from_fixture_token` must be
/// inverse, and the token space must not collide.
///
/// A collision would silently reattribute a fixture family to the wrong platform
/// — which is exactly the bug that motivated consolidating the mapping — and a
/// non-inverse pair makes coordinate selection and coverage checking disagree
/// about what a lane covers.
#[test]
fn fixture_token_mapping_round_trips() {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for &p in PlatformId::ALL {
        let tokens = p.fixture_tokens();
        assert!(!tokens.is_empty(), "{p:?} declares no fixture token");
        for &t in tokens {
            assert!(
                seen.insert(t),
                "token {t:?} claimed by more than one platform"
            );
            assert_eq!(
                PlatformId::from_fixture_token(t),
                Some(p),
                "{t:?} does not map back to {p:?}"
            );
        }
    }
}

/// Every `PlatformId::just_module` must name a module the justfile actually
/// declares. A stale name does not fail loudly — a CI job runs `just <gone> build`
/// and errors with "unknown recipe", which reads as infrastructure noise rather
/// than as the matrix having drifted.
#[test]
fn every_just_module_is_declared_by_the_justfile() {
    let Ok(justfile) = std::fs::read_to_string(nros_tests::project_root().join("justfile")) else {
        // A SKIP, not a `return`: a return from a test is a PASS over nothing.
        nros_tests::unmet!("no root justfile (out-of-tree checkout)");
    };
    for &p in PlatformId::ALL {
        // Nothing to dispatch for a platform no cell builds (PX4, dormant ESP32).
        if !nros_tests::matrix::platform_is_built(p) {
            continue;
        }
        let m = p.just_module();
        assert!(
            justfile.contains(&format!("\nmod {m} ")),
            "justfile declares no `mod {m}` (for {p:?}) — a CI job dispatching on it \
             would fail as `unknown recipe`, not as a matrix gap"
        );
    }
}

// ============================================================================
// Issue 0405 / phase-337 W3.f — PRODUCIBILITY.
//
// The issue-0196 rule, applied to the fixture BUILD: what a lane's gate demands
// must be producible by the recipes that lane actually runs.
//
// Two layers narrow a lane and they derive from one `lane-coords` computation,
// so they cannot select different SETS — but below the module level they stopped
// agreeing. `lane-coords --modules` maps `nuttx-riscv,c,zenoh` to the `nuttx`
// module (correctly: `PlatformId::just_module` says `nuttx` owns both NuttX
// witnesses), while `just nuttx build-fixtures` built only the arm side. The
// riscv fixtures lived in `build-riscv-*` recipes nothing on the lane's path
// invoked, so `just build-test-fixtures lane=tier2` finished green and
// `_lane-gate` then failed on a fixture no builder in that run could create.
//
// This gate reads the recipe graph the lane really walks — `build-fixtures` plus
// everything reachable from it through `just` dependencies and `just <module>
// <recipe>` calls in recipe BODIES (comments stripped: a `# … just nuttx
// build-riscv-c …` note is documentation, not an edge) — and asserts every
// fixture token the module owns is passed to one of the two fixture builders
// somewhere in it.
// ============================================================================

/// A parsed `just/<module>.just`: recipe name -> (dependencies, body lines).
fn parse_just_module(text: &str) -> std::collections::BTreeMap<String, (Vec<String>, String)> {
    let mut out = std::collections::BTreeMap::new();
    let mut current: Option<String> = None;
    for raw in text.lines() {
        let is_body = raw.starts_with(' ') || raw.starts_with('\t') || raw.trim().is_empty();
        if is_body {
            if let Some(name) = &current {
                // Full-line comments are prose about other recipes as often as
                // about this one; treating them as edges made this gate pass on
                // the very tree that motivated it.
                if !raw.trim_start().starts_with('#') {
                    let e: &mut (Vec<String>, String) = out.get_mut(name).unwrap();
                    e.1.push_str(raw);
                    e.1.push('\n');
                }
            }
            continue;
        }
        if raw.starts_with('#') || raw.starts_with('[') || raw.starts_with('@') {
            continue; // attribute or comment; keep the current recipe context out of it
        }
        // `name [params…]: [deps…]` — but not `NAME := value`.
        let Some(colon) = raw.find(':') else {
            current = None;
            continue;
        };
        if raw[colon..].starts_with(":=") {
            current = None;
            continue;
        }
        let head = &raw[..colon];
        let Some(name) = head.split_whitespace().next() else {
            current = None;
            continue;
        };
        if !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            current = None;
            continue;
        }
        let deps: Vec<String> = raw[colon + 1..]
            .split_whitespace()
            .map(|d| d.trim_matches(|c| c == '(' || c == ')').to_string())
            .collect();
        out.insert(name.to_string(), (deps, String::new()));
        current = Some(name.to_string());
    }
    out
}

/// A module file's text plus every file it `import`s, recursively (resolved
/// beside the importing file, as `just` does). phase-524 W4c: `just/zephyr.just`
/// keeps `build-fixtures` in its imported `zephyr-ci.just`, so reading the
/// module file alone found no root and called the module able to build nothing.
fn module_text_with_imports(file: &std::path::Path) -> String {
    let mut out = String::new();
    let mut stack = vec![file.to_path_buf()];
    let mut seen = BTreeSet::new();
    while let Some(f) = stack.pop() {
        if !seen.insert(f.clone()) {
            continue;
        }
        let text = std::fs::read_to_string(&f).unwrap_or_default();
        for line in text.lines() {
            if let Some(rest) = line.strip_prefix("import") {
                let name = rest
                    .trim()
                    .trim_start_matches('?')
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'');
                if !name.is_empty() {
                    stack.push(f.parent().unwrap_or(std::path::Path::new(".")).join(name));
                }
            }
        }
        out.push_str(&text);
        out.push('\n');
    }
    out
}

/// Fixture platform tokens produced by the recipe graph rooted at
/// `build-fixtures` in `just/<file>` for module `module`.
///
/// Two producers are recognised: the manifest builders
/// (`[workspace-]fixtures-build.sh <platform>`), and the west leaves lane
/// (`zephyr-fixture-leaves.sh`), which emits every `builder = "west"` row, so it
/// produces exactly the platforms of `lane::west_leaves()` (the same
/// `fixtures-manifest.py west-leaves` records the lane builds from).
fn producible_tokens(module: &str, file: &std::path::Path) -> BTreeSet<String> {
    let text = module_text_with_imports(file);
    let recipes = parse_just_module(&text);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stack = vec!["build-fixtures".to_string()];
    let mut tokens = BTreeSet::new();
    while let Some(name) = stack.pop() {
        if !seen.insert(name.clone()) {
            continue;
        }
        let Some((deps, body)) = recipes.get(&name) else {
            continue;
        };
        stack.extend(deps.iter().cloned());
        for line in body.lines() {
            // `[workspace-]fixtures-build.sh <platform> …`
            for marker in ["fixtures-build.sh "] {
                let mut rest = line;
                while let Some(i) = rest.find(marker) {
                    rest = &rest[i + marker.len()..];
                    if let Some(tok) = rest.split_whitespace().next() {
                        tokens.insert(tok.to_string());
                    }
                }
            }
            // The west leaves lane: every west row's coordinate platform.
            if line.contains("zephyr-fixture-leaves.sh") {
                for leaf in nros_tests::fixtures::lane::west_leaves() {
                    tokens.insert(leaf.coord.0.clone());
                }
            }
            // `just <module> <recipe>` — an edge to a sibling recipe.
            let call = format!("just {module} ");
            if let Some(i) = line.find(&call)
                && let Some(next) = line[i + call.len()..].split_whitespace().next()
            {
                stack.push(next.to_string());
            }
        }
    }
    tokens
}

#[test]
fn every_fixture_token_is_producible_by_the_module_that_owns_it() {
    let Ok(justfile) = std::fs::read_to_string(nros_tests::project_root().join("justfile")) else {
        // A SKIP, not a `return`: a return from a test is a PASS over nothing.
        nros_tests::unmet!("no root justfile (out-of-tree checkout)");
    };
    // module -> just/<file>, read from the `mod` lines rather than hardcoded, so
    // a renamed module file fails as a missing edge, not as a silent pass.
    let mut files = std::collections::BTreeMap::new();
    for line in justfile.lines() {
        if let Some(rest) = line.strip_prefix("mod ") {
            let mut it = rest.split('\'');
            let name = it.next().unwrap_or("").trim().to_string();
            if let Some(path) = it.next() {
                files.insert(name, path.to_string());
            }
        }
    }

    let mut missing = Vec::new();
    for &p in PlatformId::ALL {
        // Platforms whose fixtures are NOT produced through the two manifest
        // builders. Same exemption set as `every_runtime_cell_has_a_fixture_row`
        // above, and for the same reason — each names its real build channel:
        //   - Fvp: `just zephyr build-fvp-*`, outside `build-fixtures`.
        //     (phase-524 W4c: the west leaves lane is no longer exempt.
        //     `producible_tokens` follows the module's imports and reads
        //     `zephyr-fixture-leaves.sh` as producing every west row's platform,
        //     so ZephyrNativeSim, ZephyrQemuCortexM and ZephyrNucleoF767zi are
        //     checked, not named. Naming them is what let the new board's token
        //     go unproduced and unnoticed until the merge queue.)
        //   - a platform with its own lane (`PlatformId::own_lane`, phase-542
        //     W5): PX4's Runtime cell is built by `just px4 build-sitl-example`
        //     in the hosted `px4-sitl` job. No tier lane selects its
        //     coordinate, so no lane schedules `just px4 build-fixtures` for it,
        //     and demanding that recipe produce SITL would put PX4's upstream
        //     Python requirements on every runner that builds PX4 fixtures.
        //   - any platform with no built cell (dormant ESP32, issue 1525):
        //     `matrix::platform_is_built`, derived from `CELLS`.
        if matches!(p, PlatformId::Fvp)
            || p.own_lane().is_some()
            || !nros_tests::matrix::platform_is_built(p)
        {
            continue;
        }
        let module = p.just_module();
        let Some(file) = files.get(module) else {
            missing.push(format!(
                "{p:?}: justfile declares no `mod {module}` — nothing can build it"
            ));
            continue;
        };
        let produced = producible_tokens(module, &nros_tests::project_root().join(file));
        for &token in p.fixture_tokens() {
            if !produced.contains(token) {
                missing.push(format!(
                    "{p:?}: `just {module} build-fixtures` cannot produce fixture platform \
                     `{token}` — the recipe graph rooted there builds {produced:?}. A lane that \
                     selects this coordinate schedules that module and nothing else, so the \
                     build finishes green and the staleness gate then fails on a fixture no \
                     recipe in the run could create (issue 0405)"
                ));
            }
        }
    }
    assert!(
        missing.is_empty(),
        "lane coordinates that no recipe on the lane's own path can produce:\n{}",
        missing.join("\n")
    );
}

// ============================================================================
// Issue 0352 / phase-324 — interop/bridge cell↔test binding gates.
//
// `matrix::CELLS` is baked-only; interop/bridge cells live in `interop::CELLS`
// with a peer + direction + build channel + test. These four gates enforce the
// correspondence the fixtures.toml coordinate cannot (there is no baked fixture
// row for an interop cell — its nano side comes off the west leaves / native
// example lane and its peer is ephemeral). Together they make the issue-0341
// defect-2 drift class — a cell whose declared (platform, rmw) disagrees with
// what its test builds/runs — a gate failure rather than a silent pass.
// ============================================================================

/// G1 — test coverage. Every Runtime interop/bridge cell names a test binary
/// whose SOURCE FILE exists (`tests/<test>.rs`); every carved-out cell names no
/// test. A cell pointed at a test file that does not exist fails here.
///
/// It does NOT establish that anything is AIMED at the binary, and this doc
/// comment claimed it did ("a Runtime cell nothing runs … fails here") until
/// phase-433 W4 measured it: 9 of the 17 Runtime cells named a binary that no
/// `just` recipe and no workflow names, and all five gates here were green.
/// (They are still swept by root `just test-all`, which filters only by lane
/// coordinate — but a sweep cannot be aimed at one cell or bring up its peer,
/// and a `lane_skip!` inside one is rewritten to `<skipped>`.) That half is
/// `check-interop-cell-runners` (issue 1127), which has to live outside this
/// file — the answer is in `just/**/*.just` and `.github/workflows/`, not in
/// the table.
#[test]
fn interop_bindings_g1_every_runtime_cell_names_a_real_test() {
    let tests_dir = nros_tests::project_root().join("packages/testing/nros-tests/tests");
    let mut bad = Vec::new();
    for c in interop::CELLS {
        match c.cell.tier {
            Tier::Runtime | Tier::Gated(_) => {
                if c.test == NO_TEST {
                    bad.push(format!("{}: Runtime but carries NO_TEST", c.id));
                    continue;
                }
                if !tests_dir.join(format!("{}.rs", c.test)).is_file() {
                    bad.push(format!(
                        "{}: names test `{}` — no such tests/{}.rs",
                        c.id, c.test, c.test
                    ));
                }
            }
            Tier::CarveOut(_) | Tier::BuildOnly(_) => {
                if c.test != NO_TEST {
                    bad.push(format!(
                        "{}: non-Runtime cell must carry NO_TEST, has `{}`",
                        c.id, c.test
                    ));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "interop G1 (test coverage) violations:\n{}",
        bad.join("\n")
    );
}

/// G2 — build-coord match. Every interop cell's build channel can actually build
/// its platform, and the channel's `just` module matches the platform's. A cell
/// pointed at a channel that cannot produce its coordinate — e.g. the zephyr QoS
/// cell mis-declared to build via `LinuxFixtures` (the shape issue 0341 defect 2
/// took) — fails here.
#[test]
fn interop_bindings_g2_build_channel_matches_platform() {
    let mut bad = Vec::new();
    for c in interop::CELLS {
        if !c.build.builds_platform(c.cell.platform) {
            bad.push(format!(
                "{}: build channel {:?} cannot build platform {:?}",
                c.id, c.build, c.cell.platform
            ));
        }
        if c.build.just_module() != c.cell.platform.just_module() {
            bad.push(format!(
                "{}: build channel module {:?} ≠ platform module {:?}",
                c.id,
                c.build.just_module(),
                c.cell.platform.just_module()
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "interop G2 (build-coord) violations:\n{}",
        bad.join("\n")
    );
}

/// G3 — tier correspondence. Each cell's build recipe is `just <module> …` for
/// the same module the channel declares, so the recipe a tier runs to BUILD the
/// nano side names the module that owns it. (The runtime trigger — that the tier
/// running the test also runs this build — is enforced by the recipe living in
/// that module's fixture build, cross-ref phase-319 presence→truth.)
#[test]
fn interop_bindings_g3_build_recipe_names_its_module() {
    let mut bad = Vec::new();
    for c in interop::CELLS {
        let prefix = format!("just {} ", c.build.just_module());
        if !c.build.build_recipe().starts_with(&prefix) {
            bad.push(format!(
                "{}: build recipe {:?} does not start with {:?}",
                c.id,
                c.build.build_recipe(),
                prefix
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "interop G3 (sched task/recipe) violations:\n{}",
        bad.join("\n")
    );
}

/// G4 — peer declaration. Every cell's peer is internally consistent with its
/// cell: a single-RMW peer's rmw matches the cell, a bridge's ingress matches the
/// cell's rmw and differs from its egress. This is the check that catches an rmw
/// drift — the zephyr QoS cell reverted to Cyclonedds while its peer stays a
/// zenoh `RosEdition` fails here.
#[test]
fn interop_bindings_g4_peer_consistent_with_cell() {
    let mut bad = Vec::new();
    for c in interop::CELLS {
        if !c.peer.consistent_with(c.cell()) {
            bad.push(format!(
                "{}: peer {:?} inconsistent with cell rmw {:?}",
                c.id, c.peer, c.cell.rmw
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "interop G4 (peer-decl) violations:\n{}",
        bad.join("\n")
    );
}

/// G5 — lane narrowability. Every interop cell's coordinate must be produced by
/// at least one `fixtures.toml` row.
///
/// # What this protects (issue 0770)
///
/// A lane asks two different questions — which fixtures must be FRESH (its
/// coordinate cover) and which must EXIST (a property of the run, issue 0482).
/// They stay consistent only because the fixture resolver can NARROW: an
/// out-of-lane coordinate reports `[SKIPPED:lane]` instead of being demanded
/// fresh from a build that was told not to produce it.
///
/// That narrowing is keyed on a manifest ROW. `require_prebuilt_row_binary`
/// calls `require_coord_in_lane(&row.coord, …)`, and the path-keyed sibling
/// attributes an artifact back to a row before deciding. Either way, **a
/// coordinate no row produces cannot be narrowed** — `attribute_path` returns
/// `None`, whose documented contract is "never skip", so such a cell is
/// silently required in EVERY lane while no lane's build cover necessarily
/// contains it. The failure then surfaces far away, as a stale-fixture verdict
/// that reads like a build-system defect (issue 0445's absorbing message) and
/// gets re-diagnosed once per sweep.
///
/// Interop cells are the ones at risk, because by RFC-0051 they deliberately
/// have no `[[fixture]]` row of their OWN — the peer is ephemeral and the nano
/// side is a plain example. That is fine precisely as long as the nano side's
/// coordinate is still manifest-backed, which is what this asserts.
///
/// # Why it compares tokens through the shared mappings
///
/// `PlatformId::fixture_tokens()` is a SLICE, and `Rmw` deliberately has no
/// blessed `Display` (the same value is spelled `cyclone` by native consumers
/// and `cyclonedds` in the manifest). So this maps forward through
/// `fixture_tokens()` and backward through this file's own `rmw_from_str`,
/// rather than lowercasing an enum name — an ad-hoc normalisation of exactly
/// that kind reported two false violations while this gate was being written
/// (`ZephyrNativeSim` → `zephyrnativesim`, which matches nothing).
///
/// # Three backing tables, and one exemption
///
/// The question is never "does a `[[fixture]]` row exist" — it is "can the
/// resolver this cell reaches report `[SKIPPED:lane]`". There are three ways to
/// earn that, and all three count:
///
/// **`fixture` rows** narrow by PATH (`attribute_path` → `row_artifact_root`).
///
/// **`workspace_fixture` rows** carry a coordinate and narrow through
/// `attribute_workspace_id` / `require_workspace_in_lane` — a different
/// mechanism, the same guarantee. Counting only `kind = "fixture"` falsely
/// flagged `zephyr-qos-rust-zenoh`, whose coordinate is backed by seven
/// workspace rows and zero plain ones.
///
/// **West leaves** narrow by BUILD-DIR NAME. This third arm was missing, and
/// its absence was written down as a deliberate exemption:
///
/// > Note what is NOT exempted: `builder = "west"` rows are absent from
/// > `manifest_rows()` because west leaves are built module-level and are
/// > deliberately unattributable. A Runtime cell that could only be backed by a
/// > west row would therefore still fail here — correctly, because nothing
/// > could narrow it.
///
/// That was true when this gate was written and had already stopped being true:
/// **issue 0713** put `require_west_leaf_in_lane(build_name, …)` at the head of
/// `require_prebuilt_binary_fresh_zephyr`, so EVERY zephyr resolver — including
/// `build_zephyr_cortex_m_example` — narrows by looking the build name up in
/// `fixtures::lane::west_leaves()`, which is `fixtures-manifest.py west-leaves`,
/// which is `examples/fixtures.toml`. The rows are absent from `manifest_rows()`
/// only because that table is the PATH-attribution one; they are not absent
/// from the manifest, and they are not unnarrowable.
///
/// So the gate's REACH was narrower than the rule it enforces (the 0196 shape),
/// in the direction that reads as correctness: it rejected the first interop
/// cell whose nano side is a west EXAMPLE leaf (phase-441 W1,
/// `zephyr-cortex-m-pubsub-c-zenoh`) with a diagnosis — "no lane can narrow
/// it" — that the resolver contradicts. Note the west arm is only as good as the
/// build NAME being modelled: `require_west_leaf_in_lane` fails OPEN on a name
/// it cannot find (issue 1016), which is what `check-west-leaf-vocabulary`
/// exists to prevent and why matching here is on the manifest's own leaf table
/// rather than on a name this file invents.
///
/// **`Tier::CarveOut` cells are skipped.** A carve-out records a lane that
/// deliberately does not exist, so demanding a fixture row for it would be
/// demanding the thing the carve-out exists to say we do not build. That is
/// what `zephyr-qos-cpp-cyclone-CARVED` is, and its recorded reason says so.
#[test]
fn interop_bindings_g5_cells_are_lane_narrowable() {
    let rows = nros_tests::fixtures::lane::manifest_rows();
    let leaves = nros_tests::fixtures::lane::west_leaves();
    // Precondition, not decoration: an empty manifest would make every cell
    // below "unbacked" and this test would fail for the wrong reason — or, if
    // the loop were inverted, pass having checked nothing. Both tables, because
    // either one going empty is the same vacuity from the other direction.
    assert!(
        rows.iter().any(|r| r.kind == "fixture"),
        "no fixture rows parsed from the manifest — the check below would be vacuous"
    );
    assert!(
        !leaves.is_empty(),
        "no west leaves parsed from the manifest — the west arm below would be vacuous"
    );

    let mut bad = Vec::new();
    for c in interop::CELLS {
        // A carve-out is a recorded absence of a lane; it has no fixture on
        // purpose. See the doc comment.
        if matches!(c.cell.tier, Tier::CarveOut(_)) {
            continue;
        }
        let platform_tokens = c.cell.platform.fixture_tokens();
        let lang = c.cell.lang.as_str();
        let coord_matches = |coord: &nros_tests::fixtures::lane::Coord| {
            platform_tokens.contains(&coord.0.as_str())
                && coord.1 == lang
                && rmw_from_str(&coord.2) == Some(c.cell.rmw)
        };
        let backed = rows.iter().any(|r| {
            (r.kind == "fixture" || r.kind == "workspace_fixture") && coord_matches(&r.coord)
        })
        // The west arm — see the doc comment. A west leaf narrows by build-dir
        // NAME through `require_west_leaf_in_lane`, which reads this same table.
            || leaves.iter().any(|l| coord_matches(&l.coord));
        if !backed {
            bad.push(format!(
                "{}: coordinate {:?}/{}/{:?} is produced by NO fixtures.toml row and \
                 NO west leaf, so no lane can narrow it — it will be required fresh \
                 in every lane whose build may not cover it",
                c.id, platform_tokens, lang, c.cell.rmw
            ));
        }
    }
    assert!(
        bad.is_empty(),
        "interop G5 (lane-narrowability) violations:\n{}",
        bad.join("\n")
    );
}

/// RFC-0051 §7c (phase-510 W3) — every `tests/*.rs` binary sits in exactly ONE
/// of three places: it is a matrix [`Consumer`] (the test that answers some
/// Runtime cells), the test of an `interop::CELLS` row, or a
/// `matrix::NON_CELL_TESTS` row with the reason it answers no cell. A binary in
/// none is a runtime test the matrix cannot see — the class phase-510 measured
/// at 48 — and one in two is an assignment that says two things.
///
/// And each consumer carries its binding: a hand-listing consumer calls
/// `assert_consumer_cases(Consumer::X, …)`, a deriving one filters
/// `consumer_of(c) == Some(Consumer::X)`. A consumer whose file does neither
/// would let its case list drift from the cells assigned to it.
#[test]
fn every_test_binary_is_a_consumer_an_interop_test_or_classified() {
    use nros_tests::matrix::{Consumer, NON_CELL_TESTS};
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let binaries: BTreeSet<String> = std::fs::read_dir(&dir)
        .expect("read tests/")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "rs"))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    assert!(
        binaries.len() > 100,
        "tests/ scan found only {} binaries",
        binaries.len()
    );

    let mut owner: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for &c in Consumer::ALL {
        owner
            .entry(c.binary().to_string())
            .or_default()
            .push(format!("Consumer::{c:?}"));
    }
    let interop: BTreeSet<&str> = nros_tests::interop::CELLS
        .iter()
        .map(|c| c.test)
        .filter(|t| *t != nros_tests::interop::NO_TEST)
        .collect();
    for t in &interop {
        owner
            .entry(t.to_string())
            .or_default()
            .push("interop::CELLS".into());
    }
    for (b, _) in NON_CELL_TESTS {
        owner
            .entry(b.to_string())
            .or_default()
            .push("NON_CELL_TESTS".into());
    }

    let mut problems = Vec::new();
    for b in &binaries {
        match owner.get(b).map(|v| v.as_slice()) {
            None | Some([]) => problems.push(format!(
                "tests/{b}.rs is in no table: make it a matrix Consumer (a cell names it), \
                 an interop::CELLS test, or a NON_CELL_TESTS row with its reason"
            )),
            Some([_]) => {}
            // One binary, one role.
            Some(many) => problems.push(format!(
                "tests/{b}.rs is claimed {} times: {many:?}",
                many.len()
            )),
        }
    }
    for b in owner.keys() {
        if !binaries.contains(b) {
            problems.push(format!(
                "{b} is named by {:?} but tests/{b}.rs does not exist",
                owner[b]
            ));
        }
    }
    for &c in Consumer::ALL {
        let text =
            std::fs::read_to_string(dir.join(format!("{}.rs", c.binary()))).unwrap_or_default();
        let named = text.contains(&format!("Consumer::{c:?}"));
        let binds = text.contains("assert_consumer_cases(")
            || text.contains("assert_consumer_config_cases(")
            || text.contains("consumer_of(");
        if !(named && binds) {
            problems.push(format!(
                "tests/{}.rs is the consumer for {c:?} but carries no binding: call \
                 `assert_consumer_cases(Consumer::{c:?}, …)` or derive its cases from \
                 `consumer_of(c) == Some(Consumer::{c:?})`",
                c.binary()
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "RFC-0051 §7c partition:\n  {}",
        problems.join("\n  ")
    );
}

// ============================================================================
// phase-466 — every board's nightly job selects a test of its own board.
//
// The nightly runs ONE job per board (phase-558) through its module's `test`
// verb, scoped to that board's coordinates. A verb whose targets name no cell
// of a board leaves that board's job with nothing in lane: nightly 43679672304
// (2026-11-15) ran `FreertosPosix` and `NuttxRiscv` with 0 of 11 and 0 of 10
// selected and reported it only as a red "NOT ONE test actually ran", the night
// after the gap opened. This reads the same two facts statically: the targets
// the module's `test` recipe hands `_nextest-platform`, and, per board the
// module owns, whether one of those targets names the board, either as
// `PlatformId::<Board>` or as one of its fixture tokens (`"<token>"`, the
// coordinate prefix a lane check matches). A target names its board, or no test
// in it can be in that board's lane.
// ============================================================================

/// The test targets a recipe body hands `_nextest-platform` (its first
/// argument, a space-separated list, quoted or bare).
///
/// Issue 2997 made most of those lists DERIVED: the recipe assigns
/// `bins="$(bash scripts/test/module-consumers.sh <module>)"` and passes
/// `"$bins …"`. A `$var` token is therefore EVALUATED the way the recipe
/// evaluates it, by running the same command, so the recipe's selection has
/// one source of truth and this rule still reads what the job will select. A
/// `$var` with no such assignment in the body is an error, never an empty
/// expansion: an unread selection must not pass as "names no board".
fn nextest_platform_targets(body: &str, root: &std::path::Path) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for line in body.lines() {
        let line = line.split('#').next().unwrap_or("");
        let Some(rest) = line.split("_nextest-platform").nth(1) else {
            continue;
        };
        let rest = rest.trim_start();
        let arg = if let Some(q) = rest.strip_prefix('\'') {
            q.split('\'').next().unwrap_or("")
        } else if let Some(q) = rest.strip_prefix('"') {
            q.split('"').next().unwrap_or("")
        } else {
            rest.split_whitespace().next().unwrap_or("")
        };
        for tok in arg.split_whitespace() {
            match tok.strip_prefix('$') {
                Some(var) => out.extend(recipe_var_targets(body, var, root)?),
                None => out.push(tok.to_string()),
            }
        }
    }
    Ok(out)
}

/// Evaluates `<var>="$(bash scripts/test/module-consumers.sh <module>)"`, the
/// one computed-selection shape a `test` recipe uses, by running that script.
fn recipe_var_targets(
    body: &str,
    var: &str,
    root: &std::path::Path,
) -> Result<Vec<String>, String> {
    let var = var.trim_matches(|c| c == '{' || c == '}');
    let prefix = format!("{var}=\"$(bash scripts/test/module-consumers.sh ");
    let module = body
        .lines()
        .find_map(|l| {
            let at = l.find(&prefix)?;
            let tail = &l[at + prefix.len()..];
            Some(tail.split(')').next().unwrap_or("").trim().to_string())
        })
        .filter(|m| !m.is_empty() && !m.contains(char::is_whitespace))
        .ok_or_else(|| {
            format!(
                "`${var}` is passed to `_nextest-platform` but the recipe assigns it from no \
                 `scripts/test/module-consumers.sh <module>` call this rule can evaluate"
            )
        })?;
    let o = std::process::Command::new("bash")
        .arg(root.join("scripts/test/module-consumers.sh"))
        .arg(&module)
        .current_dir(root)
        .output()
        .map_err(|e| format!("module-consumers.sh {module}: {e}"))?;
    if !o.status.success() {
        return Err(format!(
            "module-consumers.sh {module} failed: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .map(str::to_string)
        .collect())
}

#[test]
fn every_board_job_selects_a_test_of_its_board() {
    let root = nros_tests::project_root();
    let mut problems = Vec::new();
    let mut checked = 0;
    for &p in PlatformId::ALL {
        if !nros_tests::matrix::platform_is_built(p) {
            continue;
        }
        // A board with no Runtime cell has nothing its job could select (Fvp:
        // BuildOnly examples plus one Gated cell, run by its own verb), and
        // `scripts/ci/nightly-boards.py` gives it no nightly job. The property
        // is read from `CELLS`, never named here.
        if !nros_tests::matrix::runtime_cells().any(|c| c.platform == p) {
            continue;
        }
        let m = p.just_module();
        let file = root.join("just").join(format!("{m}.just"));
        if !file.is_file() {
            continue;
        }
        let recipes = parse_just_module(&module_text_with_imports(&file));
        let Some((_, body)) = recipes.get("test") else {
            continue;
        };
        let targets = match nextest_platform_targets(body, &root) {
            Ok(t) => t,
            Err(e) => {
                problems.push(format!("{p:?}: `just {m} test`: {e}"));
                continue;
            }
        };
        if targets.is_empty() {
            // A module whose `test` verb reaches its cells another way (the
            // `linux` lane's `test-all`, Zephyr's west lane) is not this rule's.
            continue;
        }
        let mut needles = vec![format!("PlatformId::{p:?}")];
        needles.extend(p.fixture_tokens().iter().map(|t| format!("\"{t}\"")));
        let named = targets.iter().any(|t| {
            let src = root
                .join("packages/testing/nros-tests/tests")
                .join(format!("{t}.rs"));
            std::fs::read_to_string(&src)
                .map(|s| needles.iter().any(|n| s.contains(n.as_str())))
                .unwrap_or(false)
        });
        checked += 1;
        if !named {
            problems.push(format!(
                "{p:?}: `just {m} test` runs [{}], and none names the board ({}); its \
                 nightly job would select no test in lane",
                targets.join(", "),
                needles.join(" | ")
            ));
        }
    }
    assert!(
        checked > 0,
        "no board's module has a `_nextest-platform` test verb: the parse is broken"
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
