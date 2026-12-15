//! Coordinate-scoped test RUN narrowing — phase-340 W3, closing issue 0482.
//!
//! # The problem this solves
//!
//! A CI lane answers two questions with different answers (issue 0482): which
//! fixtures must be **FRESH** (its cell cover — narrow, and the whole saving)
//! and which must **EXIST** (a property of the RUN). Tier 2 was honest about
//! that only by giving up: `ci-matrix` executed the entire suite, so every
//! coordinate's fixtures had to exist, so the middle rung of the ladder cost
//! the top rung's fixture build. CLAUDE.md's own argument says an unaffordable
//! instruction gets followed selectively, "which is worse than a smaller
//! instruction followed honestly".
//!
//! Making the run narrow needs a test→coordinate mapping. Issue 0482 recorded
//! two candidate designs and why neither worked:
//!
//! * **`scripts/test/lane-filter.sh`** selects by platform-family TOKEN. Tier 2
//!   is 1-wise over platform, so every platform appears in it and platform-level
//!   filtering excludes nothing; the saving is in lang × rmw *within* a
//!   platform, which test names do not encode (issue 0357 settled that binary /
//!   test-name filtering cannot express this).
//! * **the fixture resolver** is where the test↔fixture binding physically
//!   exists — but it "identifies fixtures by PATH across ~30 hand-written
//!   functions, with no link back to the `fixtures.toml` row".
//!
//! # What changed
//!
//! The second objection is about the ~30 functions, and it dissolves once the
//! link is DERIVED instead of hand-written. Every one of those functions
//! computes a path under the manifest row's own artifact root — which is not a
//! coincidence but a requirement, because that is where the build writes. So
//! `fixtures-manifest.py` exports `row_artifact_root()` beside `row_coord()`
//! and this module inverts it: **resolved path → manifest row → coordinate**.
//! No per-resolver edit, no second list to drift (the #328 shape), and the
//! coordinate is `row_coord`'s — the same function `matches_filters` uses to
//! decide whether to BUILD the row.
//!
//! Measured over the manifest as shipped: all 240 buildable `[[fixture]]` rows
//! have DISTINCT artifact roots, so the inversion is exact, not heuristic.
//! [`crate::fixtures::lane`]'s round-trip gate (`tests/lane_run_narrowing.rs`)
//! asserts it stays that way.
//!
//! Workspace rows are attributed by `id` instead: both workspace resolvers take
//! the `fixture_id` already, and several rows legitimately share one `dir`.
//!
//! # One computation, stated precisely
//!
//! ```text
//! BUILD  skips row R  ⟺  ({row_coord(R)} ∪ serves(R)) ∩ lane_coords = ∅   (fixtures-manifest.py --coords-from)
//! RUN    skips row R  ⟺  ({row_coord(R)} ∪ serves(R)) ∩ lane_coords = ∅   (this module)
//! ```
//!
//! `serves(R)` is empty for almost every row. A peer row names the coordinates
//! of the cells that use it (issue 2139), so it is in every lane one of them is.
//!
//! Same predicate, same `row_coord`, same coordinate file. That is the
//! non-negotiable issue 0482 leaves behind: build-set and run-set must derive
//! from ONE computation, because two derivations of one coordinate drift
//! silently — which is exactly how 67 of 240 rows ended up in no lane at all.
//!
//! # Why this cannot launder "never built" into "skipped" (issue 0445)
//!
//! The skip is keyed on **"this row's coordinate is outside the lane"** and
//! never on "the artifact is missing":
//!
//! * A coordinate INSIDE the lane never skips. A missing or stale in-lane
//!   fixture fails exactly as hard as it did before — [`require_in_lane`] runs
//!   before the existence check and returns `Ok` for it.
//! * A path that attributes to NO row never skips (fail closed). Families built
//!   module-level rather than by coordinate — the compile-check lane — keep
//!   today's hard failure, which is correct: their build is not narrowed
//!   either, so nothing is missing.
//!
//!   The Zephyr west leaves were in that list and no longer belong there
//!   (issue 0713). They are not unattributable in principle — they have
//!   manifest rows — only unattributable BY PATH, because west writes into the
//!   Zephyr build root rather than under `row_artifact_root`. And the premise
//!   stopped holding when phase-350 W1.b narrowed the zephyr build by
//!   coordinate: their build IS narrowed, so a fail-closed resolve fails on an
//!   image the lane deliberately never built. They take the coordinate route
//!   instead, via [`require_west_leaf_in_lane`] keyed on the build-dir name
//!   both halves already agree on.
//! * With `NROS_TEST_COORDS` unset there is no narrowing at all and this module
//!   does no work (it does not even read the manifest).
//! * A `NROS_TEST_COORDS` that names a missing or empty file is a HARD ERROR,
//!   not "no narrowing" — an empty selection would silently skip the whole
//!   suite and report green. Same refusal `_coords_for` makes in
//!   `fixtures-manifest.py` and `nros_lane_coords_file` makes in
//!   `fixture-lane.sh`.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::OnceLock,
};

use crate::{TestResult, project_root};

/// The env var naming the coordinate file that scopes this RUN.
///
/// Set by `just ci-matrix` / `ci-matrix-nightly` to the SAME
/// `nros_lane_coords_file` output that scoped the lane's fixture build and its
/// staleness gate. Deliberately a distinct name from the build-side
/// `NROS_FIXTURE_COORDS`: that one is exported into fixture BUILD scripts and a
/// test process must not inherit a build's narrowing by accident. They are
/// bound by `CiLane::run_scope`, not by sharing a spelling.
pub const RUN_COORDS_ENV: &str = "NROS_TEST_COORDS";

/// A fixture coordinate, in the spelling `examples/fixtures.toml` uses.
pub type Coord = (String, String, String);

/// One buildable row of a coordinate-bearing manifest table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// `fixture` or `workspace_fixture`.
    pub kind: String,
    pub coord: Coord,
    pub dir: String,
    pub id: String,
    /// Repo-relative dir the row's artifacts land in (`row_artifact_root`).
    pub artifact_root: String,
    /// Issue 2139 — the coordinates of the cells that use this row as a peer
    /// (`row_serves`). Empty for almost every row.
    pub serves: Vec<Coord>,
}

impl Row {
    /// `platform,lang,rmw` — the line format of a lane-coords file.
    pub fn coord_str(&self) -> String {
        format!("{},{},{}", self.coord.0, self.coord.1, self.coord.2)
    }

    /// The most useful name for a human: workspace rows are known by `id`,
    /// plain rows by `dir`.
    pub fn label(&self) -> &str {
        if self.id.is_empty() {
            &self.dir
        } else {
            &self.id
        }
    }
}

static ROWS: OnceLock<Vec<Row>> = OnceLock::new();
static RUN_COORDS: OnceLock<Option<BTreeSet<Coord>>> = OnceLock::new();

/// Every buildable row of both coordinate-bearing tables, from
/// `fixtures-manifest.py coords`.
///
/// Shelling into the manifest reader rather than parsing `fixtures.toml` here
/// is the point: `row_coord` and `row_artifact_root` stay the single
/// computations. `nros-tests` already shells into this script for
/// `current_workspace_fixture_record`, so the precedent and the cost are known.
/// Read at most once per nextest RUN ([`crate::run_shared`]), and only when a
/// lane actually narrows the run.
pub fn manifest_rows() -> &'static [Row] {
    ROWS.get_or_init(|| {
        let root = project_root();
        let out = crate::run_shared::output(
            std::process::Command::new("python3")
                .arg(root.join("scripts/build/fixtures-manifest.py"))
                .arg("coords")
                .current_dir(&root),
        );
        let out = match out {
            Ok(o) if o.status.success() => o,
            // A manifest we cannot read must not silently mean "attribute
            // nothing", because that reads as "nothing is out of lane" and the
            // run then hard-fails on fixtures the lane deliberately skipped —
            // the confusing half of 0482, back again. Panic naming the cause.
            Ok(o) => panic!(
                "fixtures-manifest.py coords failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr)
            ),
            Err(e) => panic!("could not run fixtures-manifest.py coords: {e}"),
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut rows = Vec::new();
        for line in text.lines().filter(|l| !l.is_empty()) {
            let f: Vec<&str> = line.split('\x1f').collect();
            assert_eq!(
                f.len(),
                9,
                "unexpected `coords` record shape (expected 9 \\x1f-separated \
                 fields: kind, platform, lang, rmw, dir, id, artifact_root, \
                 builder, serves): {line:?}"
            );
            // phase-350 W1 — `west` rows are OUT of the coordinate-narrowed run
            // set, because they are out of the coordinate-narrowed BUILD set:
            // `just zephyr build-fixtures` selects leaves module-level, not by
            // coordinate (the `NROS_FIXTURE_COORDS` plumbing stops at the
            // platform fan-out). This module's whole contract is that the two
            // sides skip the SAME rows, so a row the build cannot omit must not
            // be one the run does.
            //
            // phase-350 W1.b flips them in: once the zephyr lane narrows by
            // coordinate, dropping this filter makes
            // `every_omittable_row_is_attributable_from_its_artifacts` demand a
            // real `row_artifact_root` for them — which is W1.d, and is the
            // right ordering pressure rather than an accident.
            if f[7] == "west" {
                continue;
            }
            rows.push(Row {
                kind: f[0].to_string(),
                coord: (f[1].to_string(), f[2].to_string(), f[3].to_string()),
                dir: f[4].to_string(),
                id: f[5].to_string(),
                artifact_root: f[6].to_string(),
                serves: parse_serves(f[8]),
            });
        }
        rows
    })
}

/// Parse the `coords` record's `serves` field: `;`-separated
/// `platform,lang,rmw` triples, empty for a row that serves no other cell.
pub fn parse_serves(field: &str) -> Vec<Coord> {
    field
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|s| {
            let p: Vec<&str> = s.split(',').collect();
            assert_eq!(p.len(), 3, "unexpected `serves` coordinate {s:?}");
            (p[0].to_string(), p[1].to_string(), p[2].to_string())
        })
        .collect()
}

/// One `builder = "west"` leaf: its west build-dir NAME and its coordinate.
///
/// phase-350 W1.b. West leaves reach the lane by COORDINATE, never by path —
/// the same route issue 0517's multi-row leaves take, and for a stronger
/// reason: their artifacts do not land under the row's `dir` at all, but in the
/// Zephyr WORKSPACE, whose root is a host fact no manifest can name. So the key
/// is the build-dir name, which the BUILD and the RUN both already have.
#[derive(Debug, Clone)]
pub struct WestLeaf {
    pub build_name: String,
    pub coord: Coord,
    pub dir: String,
    /// A build-only leaf (a derived board example): built with no isolation
    /// values, so no test may run it ([`refuse_build_only_leaf`]).
    pub build_only: bool,
}

static WEST_LEAF_FIELDS: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();

/// The `west-leaves` record layout, from `fixtures-manifest.py
/// west-leaf-fields` (`scripts/lib/west_leaf_fields.py`): the ONE definition
/// every reader takes its columns from, so this side reads columns by NAME.
pub fn west_leaf_fields() -> &'static [String] {
    WEST_LEAF_FIELDS.get_or_init(|| {
        let root = project_root();
        let out = crate::run_shared::output(
            std::process::Command::new("python3")
                .arg(root.join("scripts/build/fixtures-manifest.py"))
                .arg("west-leaf-fields")
                .current_dir(&root),
        );
        match out {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect(),
            Ok(o) => panic!(
                "fixtures-manifest.py west-leaf-fields failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr)
            ),
            Err(e) => panic!("could not run fixtures-manifest.py west-leaf-fields: {e}"),
        }
    })
}

static WEST_LEAVES: std::sync::OnceLock<Vec<WestLeaf>> = std::sync::OnceLock::new();

/// Every west leaf, from `fixtures-manifest.py west-leaves`.
pub fn west_leaves() -> &'static [WestLeaf] {
    WEST_LEAVES.get_or_init(|| {
        let root = project_root();
        let out = crate::run_shared::output(
            std::process::Command::new("python3")
                .arg(root.join("scripts/build/fixtures-manifest.py"))
                .arg("west-leaves")
                .current_dir(&root),
        );
        let out = match out {
            Ok(o) if o.status.success() => o,
            Ok(o) => panic!(
                "fixtures-manifest.py west-leaves failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr)
            ),
            Err(e) => panic!("could not run fixtures-manifest.py west-leaves: {e}"),
        };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        text.lines()
            .filter(|l| !l.is_empty())
            .map(parse_west_leaf)
            .collect()
    })
}

/// One `west-leaves` record → a [`WestLeaf`].
///
/// Split out of [`west_leaves`] so the property that matters can be tested on
/// an input the shipped manifest does not contain — a record whose BOARD and
/// whose COORDINATE disagree. Any implementation that derives the coordinate
/// from the board answers differently on such a record, which is the whole
/// point: this side is the RUN's skip predicate and `--coords-from` is the
/// BUILD's, and the two must be one computation.
fn parse_west_leaf(line: &str) -> WestLeaf {
    parse_west_leaf_with(line, west_leaf_fields())
}

/// One column of a `west-leaves` record, by NAME (the layout in
/// `scripts/lib/west_leaf_fields.py`), for a reader that needs a column
/// [`WestLeaf`] does not carry. Panics on a record of the wrong width.
pub fn west_leaf_column(line: &str, name: &str) -> String {
    let fields = west_leaf_fields();
    let f: Vec<&str> = line.split('\x1f').collect();
    assert_eq!(
        f.len(),
        fields.len(),
        "unexpected `west-leaves` record shape (expected {} fields): {line:?}",
        fields.len()
    );
    let i = fields
        .iter()
        .position(|n| n == name)
        .unwrap_or_else(|| panic!("the west-leaves layout has no `{name}` column"));
    f[i].to_string()
}

/// [`parse_west_leaf`] over a given layout, for tests.
fn parse_west_leaf_with(line: &str, fields: &[String]) -> WestLeaf {
    let f: Vec<&str> = line.split('\x1f').collect();
    // An exact count, not a lower bound: the emitter and this reader drifting
    // apart is what this catches, and the layout is the one in
    // `scripts/lib/west_leaf_fields.py`.
    assert_eq!(
        f.len(),
        fields.len(),
        "unexpected `west-leaves` record shape (expected {} \\x1f-separated \
         fields, the layout in scripts/lib/west_leaf_fields.py): {line:?}",
        fields.len()
    );
    let col = |name: &str| -> &str {
        let i = fields
            .iter()
            .position(|n| n == name)
            .unwrap_or_else(|| panic!("the west-leaves layout has no `{name}` column"));
        f[i]
    };
    // issue 1016 — the coordinate is READ, not re-derived. It used to be
    // rebuilt from `board` and the rmw LABEL with two local special cases
    // (`mps2_an385` → `zephyr-cortex-m`, `default` → `zenoh`), faithful mirrors
    // of `row_coord` that nothing held there: a drift would be a leaf the lane
    // omits and the run demands (issue 0828's shape for the west table).
    let coord: Vec<&str> = col("coord").split(',').collect();
    assert_eq!(
        coord.len(),
        3,
        "west leaf {:?}: `coord` must be `platform,lang,rmw`, got {:?}",
        col("build_name"),
        col("coord")
    );
    WestLeaf {
        build_name: col("build_name").to_string(),
        coord: (
            coord[0].to_string(),
            coord[1].to_string(),
            coord[2].to_string(),
        ),
        dir: col("dir").to_string(),
        build_only: col("build_only") == "1",
    }
}

/// Refuse to run the west leaf built into `build_name` when it is BUILD-ONLY.
///
/// A build-only leaf (a derived board example) is built with no isolation
/// values: it bakes the image's own default router, which is what a user who
/// copies the example gets, and which a test sharing the host would dial. So
/// a build-only leaf may be BUILT by a lane and never RUN by one, and this is
/// what makes that an invariant rather than a convention: every west resolver
/// reaches [`require_west_leaf_in_lane`], which asks here first.
pub fn refuse_build_only_leaf(build_name: &str, leaves: &[WestLeaf]) -> TestResult<()> {
    match leaves.iter().find(|l| l.build_name == build_name) {
        Some(l) if l.build_only => Err(crate::TestError::BuildFailed(format!(
            "west leaf `{build_name}` is build-only (a board example, built with \
             no isolation values): no test may run it. Give the test its own \
             fixture row instead."
        ))),
        _ => Ok(()),
    }
}

/// The west build-directory name an image was linked in, i.e. the `<name>` of
/// `<zephyr-build-root>/<name>/zephyr/zephyr.{exe,elf}`.
///
/// That shape is not a convention this function imposes — it is where west
/// writes, so every zephyr resolver already spells it, and it is the same
/// `build_name` `fixtures-manifest.py west-leaves` keys its coordinate on.
/// `None` for a path of any other shape, which [`require_west_leaf_in_lane`]
/// treats as fail-closed: run it.
///
/// Lives HERE rather than in `fixtures::binaries` (issue 1016) because both of
/// its consumers ask a lane question — "which coordinate is this image?" — and
/// a second spelling of the shape is how the two answers would drift.
pub fn west_build_name(zephyr_exe: &Path) -> Option<&str> {
    let dir = zephyr_exe.parent()?;
    if dir.file_name()? != "zephyr" {
        return None;
    }
    dir.parent()?.file_name()?.to_str()
}

static WEST_LEAF_LINES: OnceLock<BTreeMap<String, Vec<String>>> = OnceLock::new();

/// Issue 2804 — each west leaf's Zephyr lines, from `fixtures-manifest.py
/// west-leaf-lines`: the lines its board STATES (`[board.zephyr] lines`). The
/// same table the fixture build filters on (`west-leaves --line`), so a leaf
/// the build omits for this line is one the run deselects.
pub fn west_leaf_lines() -> &'static BTreeMap<String, Vec<String>> {
    WEST_LEAF_LINES.get_or_init(|| {
        let root = project_root();
        let out = crate::run_shared::output(
            std::process::Command::new("python3")
                .arg(root.join("scripts/build/fixtures-manifest.py"))
                .arg("west-leaf-lines")
                .current_dir(&root),
        );
        let out = match out {
            Ok(o) if o.status.success() => o,
            Ok(o) => panic!(
                "fixtures-manifest.py west-leaf-lines failed ({}): {}",
                o.status,
                String::from_utf8_lossy(&o.stderr)
            ),
            Err(e) => panic!("could not run fixtures-manifest.py west-leaf-lines: {e}"),
        };
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| {
                let (name, lines) = l.split_once('\x1f').unwrap_or_else(|| {
                    panic!("unexpected `west-leaf-lines` record (expected 2 fields): {l:?}")
                });
                (
                    name.to_string(),
                    lines.split(',').map(str::to_string).collect(),
                )
            })
            .collect()
    })
}

/// Why the west leaf `build_name` is not on `line`, or `None` when it is (or
/// when the table does not name it: an unmodelled leaf runs, fail-closed, the
/// same rule as [`require_west_leaf_in_lane`]'s coordinate arm).
pub fn off_line_reason(
    build_name: &str,
    line: &str,
    table: &BTreeMap<String, Vec<String>>,
) -> Option<String> {
    let lines = table.get(build_name)?;
    (!lines.iter().any(|l| l == line)).then(|| {
        format!(
            "west leaf `{build_name}` is for a board that builds on Zephyr {} only; \
             this run is the {line} line (`[board.zephyr] lines` in its descriptor)",
            lines.join(", ")
        )
    })
}

/// Skip when the west leaf built into `build_name` is outside this run's lane.
///
/// phase-350 W1.b closed the loop the build side had opened: the zephyr lane
/// now narrows by coordinate, so a lane build legitimately omits leaves — and
/// without this the run would resolve one of those and fail on a fixture it had
/// deliberately not built. That asymmetry is what `lane_run_narrowing` gates
/// against for every other family.
///
/// Unknown `build_name` is NOT a skip: an unrecognised leaf is a resolver the
/// manifest does not model, and guessing "out of lane" there would silently
/// stop running it. Fail-closed means run it.
///
/// Failing open is the right default and it is also a hole with no floor
/// (issue 1016). A build-dir name absent from the manifest is, by construction,
/// emitted by NO lane's build and skippable by NO lane's run, so its verdict is
/// always a missing-or-stale message — which reads character-for-character like
/// a cell that ran and failed. The floor is `check-west-leaf-vocabulary.py`.
pub fn require_west_leaf_in_lane(build_name: &str, label: &str) -> TestResult<()> {
    refuse_build_only_leaf(build_name, west_leaves())?;
    if let Some(reason) = west_leaf_out_of_lane(build_name, label) {
        crate::lane_skip!("{reason}");
    }
    // In lane (or unmodelled, which runs): the resolution is evidence of its
    // board (RFC-0114 D13.1), as a west leaf, named by its build dir.
    if let Some(leaf) = west_leaves().iter().find(|l| l.build_name == build_name) {
        super::evidence::record_coord_if_enabled(build_name, "west_leaf", &leaf.coord);
    }
    Ok(())
}

/// Why the west leaf built into `build_name` is outside this run's lane, or
/// `None` when it is in (or the manifest does not model it: fail closed, run).
///
/// The decision behind [`require_west_leaf_in_lane`], without the skip, for a
/// test that AUDITS rows (#6225): one out-of-lane row must not skip the
/// whole loop, and a loop that scoped a west row through [`manifest_rows`],
/// which drops west rows, read every unbuilt leaf as an UNMET red. Keyed on the
/// LINE and the COORDINATE only, never on whether an artifact exists, so an
/// in-lane leaf that is missing still fails (issue 1620's rule).
pub fn west_leaf_out_of_lane(build_name: &str, label: &str) -> Option<String> {
    west_leaf_out_of_lane_within(
        build_name,
        label,
        &crate::zephyr::zephyr_line(),
        west_leaf_lines(),
        west_leaves(),
        run_coords(),
    )
}

/// [`west_leaf_out_of_lane`] with the run's line, tables and lane supplied
/// rather than read, so both arms are testable without the environment.
pub fn west_leaf_out_of_lane_within(
    build_name: &str,
    label: &str,
    line: &str,
    lines: &BTreeMap<String, Vec<String>>,
    leaves: &[WestLeaf],
    coords: Option<&BTreeSet<Coord>>,
) -> Option<String> {
    // Issue 2804 — the LINE first, and whatever the coordinate scope: the line
    // is a property of the run (`NROS_ZEPHYR_VERSION`), and a leaf whose board
    // is not on it has no fixture to find, so probing for one turned a board
    // the line does not support into an UNMET red.
    if let Some(reason) = off_line_reason(build_name, line, lines) {
        return Some(format!("{label}: {reason}"));
    }
    let coords = coords?;
    let leaf = leaves.iter().find(|l| l.build_name == build_name)?;
    skip_reason_for_coord(&leaf.coord, label, coords)
}

/// Parse a lane-coords file body. Same format and same refusals as
/// `_coords_for` in `fixtures-manifest.py` — one `platform,lang,rmw` per line,
/// `#` comments allowed, and an EMPTY selection is refused rather than treated
/// as "select nothing", which would report a green suite that ran no fixture at
/// all.
///
/// Split out of [`run_coords`] so the refusals are testable without an
/// environment variable and a `OnceLock` that has already latched.
pub fn parse_coords(text: &str, label: &str) -> BTreeSet<Coord> {
    let coords: BTreeSet<Coord> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| {
            let p: Vec<&str> = l.split(',').map(str::trim).collect();
            assert_eq!(
                p.len(),
                3,
                "{label}: expected `platform,lang,rmw`, got {l:?}"
            );
            (p[0].to_string(), p[1].to_string(), p[2].to_string())
        })
        .collect();
    assert!(
        !coords.is_empty(),
        "{label}: no coordinates — refusing to narrow the run to nothing (every \
         fixture would report as out-of-lane and the suite would report green \
         having run nothing)"
    );
    coords
}

/// The coordinate set this RUN is scoped to, or `None` when it is not scoped.
///
/// Panics on a `NROS_TEST_COORDS` that names nothing readable or selects
/// nothing — see the module docs.
pub fn run_coords() -> Option<&'static BTreeSet<Coord>> {
    RUN_COORDS
        .get_or_init(|| {
            let raw = std::env::var_os(RUN_COORDS_ENV)?;
            let raw = PathBuf::from(raw);
            if raw.as_os_str().is_empty() {
                return None;
            }
            let path = if raw.is_absolute() {
                raw
            } else {
                project_root().join(raw)
            };
            let text = std::fs::read_to_string(&path).unwrap_or_else(|e| {
                panic!(
                    "{RUN_COORDS_ENV}={} is unreadable ({e}). It must name the \
                     lane-coords file that scoped this run's fixture build; an \
                     unreadable one would silently un-narrow the run.",
                    path.display()
                )
            });
            Some(parse_coords(&text, &path.display().to_string()))
        })
        .as_ref()
}

/// The manifest row a resolved fixture artifact belongs to, or `None`.
///
/// Matches the LONGEST `artifact_root` that is a path-component prefix of
/// `path`. Component-wise on purpose: a textual prefix would let
/// `…/talker/target` claim `…/talker/target-xrce`, which is a DIFFERENT row at
/// a different coordinate.
///
/// `None` for anything outside the manifest's artifact roots — the shared
/// `build/cargo-fixtures/<platform>` dirs (phase-226.D), the Zephyr west build
/// roots, the compile-check lane. Callers must treat `None` as "do not skip".
///
/// The shared group dirs are not therefore unskippable: their resolver knows
/// the group's PLATFORM and asks the platform-level question
/// ([`platforms_selected`], issue 1684) before its presence check. That is a
/// different, coarser decision made by the caller that holds the platform —
/// this function still never guesses a row for a path it cannot attribute.
///
/// Also `None` when the longest match is AMBIGUOUS — see [`attribute_path_in`].
pub fn attribute_path(path: &Path) -> Option<&'static Row> {
    let root = project_root();
    let rel = path.strip_prefix(&root).unwrap_or(path);
    attribute_path_in(manifest_rows(), rel)
}

/// [`attribute_path`] over an explicit row set, so the rule can be tested on
/// inputs the shipped manifest does not contain.
///
/// # Ambiguity is `None`, not "the first one"
///
/// issue 0517 — the longest-match rule assumed at most one row per artifact
/// root, which holds today: measured over the manifest, 0 `kind = "fixture"`
/// roots are shared by more than one row and 0 map to more than one coordinate.
/// It holds because the authored `target_dir` column separates the variants, so
/// `(dir, target_dir)` is effectively the row id — and phase-340 W2.d wants that
/// column gone, which would collapse 52 roots onto shared prefixes.
///
/// Picking the first of several equally-long matches would then attribute an
/// artifact to a row that did not produce it, and the consequence is not a
/// missing file: the run would skip or run the wrong cell against a real binary
/// built with different features. So a tie between rows at DIFFERENT
/// coordinates fails closed, and the caller's existing contract for `None` —
/// never skip — makes that loud rather than silent.
///
/// A tie between rows at the SAME coordinate is not ambiguous for this
/// question: the answer this function exists to give is the coordinate.
/// (`[[workspace_fixture]]` rows are excluded before the tie can arise; several
/// of them legitimately share one build dir and are resolved by `id` instead —
/// see [`attribute_workspace_id`].)
pub fn attribute_path_in<'a>(rows: &'a [Row], rel: &Path) -> Option<&'a Row> {
    let mut best: Option<&'a Row> = None;
    let mut ambiguous = false;
    for row in rows {
        if row.kind != "fixture" || row.artifact_root.is_empty() {
            continue;
        }
        if !path_under(rel, Path::new(&row.artifact_root)) {
            continue;
        }
        match best {
            Some(b) if row.artifact_root.len() > b.artifact_root.len() => {
                best = Some(row);
                ambiguous = false;
            }
            Some(b) if row.artifact_root.len() == b.artifact_root.len() => {
                ambiguous |= row.coord != b.coord;
            }
            Some(_) => {}
            None => best = Some(row),
        }
    }
    if ambiguous { None } else { best }
}

/// Is `path` inside `dir`, comparing whole path COMPONENTS?
///
/// A textual `starts_with` would say `examples/x/target` contains
/// `examples/x/target-zenoh/bin` — a different row at a different coordinate, or
/// (when the variant row is `skip_build` and therefore absent from the manifest)
/// no row at all. Either way a textual rule attributes an artifact to a row that
/// did not produce it, and the run then skips or runs the wrong cell.
///
/// Split out and given synthetic inputs in the tests below on purpose: against
/// the real manifest the longest-match rule happens to hide the difference, so a
/// test that only exercised `attribute_path` would pass under both rules and
/// gate nothing.
///
/// `pub(crate)` for [`crate::fixtures::groups`], which inverts `artifact_root`
/// for a different question (which shared cargo group did the build redirect
/// this row into?) and must answer containment identically — the two
/// inversions disagreeing is the same defect in two places.
pub(crate) fn path_under(path: &Path, dir: &Path) -> bool {
    let p: Vec<_> = path.components().collect();
    let d: Vec<_> = dir.components().collect();
    p.len() >= d.len() && p[..d.len()] == d[..]
}

/// The `[[workspace_fixture]]` row with this `id`, or `None`.
pub fn attribute_workspace_id(fixture_id: &str) -> Option<&'static Row> {
    manifest_rows()
        .iter()
        .find(|r| r.kind == "workspace_fixture" && r.id == fixture_id)
}

/// Whether `row` is inside `coords` — THE run-side selection predicate.
///
/// Exposed (and taking the coordinate set explicitly) so a gate can compare it
/// against `fixtures-manifest.py list --coords-from`, which is the build-side
/// selection, without an environment variable or a fixture. That comparison is
/// the invariant this module exists for; see `tests/lane_run_narrowing.rs`.
///
/// Issue 2139 — a row is also in the lane when a coordinate it `serves` is:
/// the same test as `row_in_coords` in `fixtures-manifest.py`, so a peer the
/// build includes for a consuming cell is one the run resolves rather than
/// skips.
pub fn is_in_lane(row: &Row, coords: &BTreeSet<Coord>) -> bool {
    coords.contains(&row.coord) || row.serves.iter().any(|c| coords.contains(c))
}

/// Is an ABSENT artifact for `row` a broken promise in this run? Issue 1620.
///
/// For a test that AUDITS rows — walks `manifest_rows()` and checks whatever
/// was built — rather than resolving one fixture. Such a loop cannot take a
/// resolver's skip (one out-of-lane row would skip the whole test), and before
/// this it answered every absence with `continue; // not built for this lane`,
/// which in a coordinate-scoped run silently dropped rows the lane DID select:
/// issue 0584's laundering with no skip line for any scan to see.
///
/// True exactly when `absent_fixture_verdict_in` (in `fixtures::binaries`) would
/// panic for a resolver: the run is scoped by coordinate and the row is inside
/// it. (The light tier's ~~`NROS_FIXTURES_OPTIONAL`~~ opt-out was a third condition;
/// issue 1758 removed it — an absent fixture is never a skip.)
pub fn absent_row_breaks_promise(row: &Row) -> bool {
    run_coords().is_some_and(|c| is_in_lane(row, c))
}

/// Skip when a coordinate the caller ALREADY resolved is outside this run's
/// lane — issue 0517 step 1.
///
/// The row-keyed twin of [`require_in_lane`]. A resolver that selected its row
/// by configuration knows the coordinate outright, and making it hand back a
/// path so `attribute_path` can re-derive that same row is what forces a
/// per-variant LEAF directory to exist at all. The bytes have not lived in one
/// since phase-340 B3 — all 124 cargo rows build into
/// `build/cargo-fixtures/<slug>` — so the leaf path was serving purely as a key,
/// and this is that key without the path.
///
/// `label` is for the message only; pass the row's dir.
pub fn require_coord_in_lane(coord: &Coord, label: &str) -> TestResult<()> {
    require_coord_in_lane_within(coord, label, run_coords())
}

/// [`require_coord_in_lane`] with this run's lane supplied rather than read —
/// issue 1313.
///
/// One spelling of the decision, with the environment lifted to the boundary.
/// `run_coords()` latches a process-wide `OnceLock` over `NROS_TEST_COORDS`, so
/// a test that needed the un-narrowed answer had only one lever: `remove_var`
/// before anything else latched. That is a write to the process environment
/// racing every sibling's read of it (issue 1313's shape), plus an ORDERING
/// requirement across tests that no harness guarantees —
/// `the_row_resolver_uses_the_carve_out_profile`'s own comment said as much
/// ("it must precede the first `lane::run_coords` call"). Passing `None` says
/// the same thing with no global state and no ordering.
pub fn require_coord_in_lane_within(
    coord: &Coord,
    label: &str,
    coords: Option<&BTreeSet<Coord>>,
) -> TestResult<()> {
    require_coord_evidenced_in_lane(coord, label, label, "coord", coords)
}

/// [`require_coord_in_lane_within`], recording the resolution as evidence of
/// its board (RFC-0114 D13.1) once the lane has not skipped it: `id` names what
/// was resolved and `kind` how.
fn require_coord_evidenced_in_lane(
    coord: &Coord,
    label: &str,
    id: &str,
    kind: &str,
    coords: Option<&BTreeSet<Coord>>,
) -> TestResult<()> {
    if let Some(coords) = coords
        && let Some(reason) = skip_reason_for_coord(coord, label, coords)
    {
        crate::lane_skip!("{reason}");
    }
    super::evidence::record_coord_if_enabled(id, kind, coord);
    Ok(())
}

/// [`require_coord_in_lane_within`] for a row the caller already SELECTED
/// (`fixtures::groups::GroupRow`), honouring the coordinates it `serves`.
///
/// phase-524 W4c -- issue 2139 made a peer row in lane when a cell it serves
/// is (`is_in_lane`, and the BUILD's `row_in_coords`), but the row-keyed
/// resolver asked about `row.coord` alone. So a lane narrowed to a consuming
/// cell's coordinate BUILT the peer (the build reads `serves`) and the RUN
/// skipped it as out of lane: the Nucleo Renode cell's host listener did
/// exactly that under `NROS_TEST_COORDS=zephyr-nucleo-f767zi,c,zenoh`. The
/// `serves` list is the `coords` record's, found by the row's identity
/// (`artifact_root`, `dir`, coordinate), so the two sides read one field.
pub fn require_row_in_lane_within(
    coord: &Coord,
    dir: &str,
    artifact_root: &str,
    coords: Option<&BTreeSet<Coord>>,
) -> TestResult<()> {
    if let Some(sel) = coords {
        let served = manifest_rows().iter().any(|r| {
            r.coord == *coord
                && r.dir == dir
                && r.artifact_root == artifact_root
                && r.serves.iter().any(|c| sel.contains(c))
        });
        if served {
            // A peer row run for a cell it serves is evidence too.
            super::evidence::record_coord_if_enabled(dir, "served_peer", coord);
            return Ok(());
        }
    }
    require_coord_in_lane_within(coord, dir, coords)
}

/// [`skip_reason_for_path`] for a coordinate the caller already resolved — the
/// decision behind [`require_coord_in_lane`], minus the environment.
///
/// Split out for the reason the other two are: it is the ONLY way to exercise
/// this arm in both directions without latching a process-wide `OnceLock`. The
/// arm needs its own coverage because it is the route every MULTI-row leaf now
/// takes — issue 0517 step 3 made those leaves unattributable by path, so
/// `skip_reason_for_path` cannot answer for them and a lane gate written only
/// against paths silently stops covering them (which is how the same step left
/// `bins/int32-sink`'s three rows unskippable).
pub fn skip_reason_for_coord(
    coord: &Coord,
    label: &str,
    coords: &BTreeSet<Coord>,
) -> Option<String> {
    (!coords.contains(coord)).then(|| out_of_lane_coord(label, coord))
}

/// Issue 1874 -- the rows on `platform` whose crate BUILDS `binary_name`: its
/// `[package] name`, or a `[[bin]] name`, in `<row.dir>/Cargo.toml`.
///
/// A shared group dir (`build/cargo-fixtures/<platform>`) attributes to no row
/// by PATH (issue 1684), but every binary in it has a name, and the name is
/// the crate's. Exactly one producing row is an attribution; none or several
/// is not, and the caller must then keep failing closed.
pub fn rows_producing_binary(platform: &str, binary_name: &str) -> Vec<&'static Row> {
    rows_producing_binary_in(
        manifest_rows(),
        &crate::project_root(),
        platform,
        binary_name,
    )
}

/// [`rows_producing_binary`] over given rows and root, for tests.
pub fn rows_producing_binary_in<'a>(
    rows: &'a [Row],
    root: &Path,
    platform: &str,
    binary_name: &str,
) -> Vec<&'a Row> {
    rows.iter()
        .filter(|r| r.coord.0 == platform)
        .filter(|r| {
            let Ok(text) = std::fs::read_to_string(root.join(&r.dir).join("Cargo.toml")) else {
                return false;
            };
            let Ok(doc) = text.parse::<toml::Table>() else {
                return false;
            };
            let pkg = doc
                .get("package")
                .and_then(|p| p.get("name"))
                .and_then(toml::Value::as_str);
            let bins = doc
                .get("bin")
                .and_then(toml::Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|b| b.get("name").and_then(toml::Value::as_str));
            pkg == Some(binary_name) || bins.into_iter().any(|b| b == binary_name)
        })
        .collect()
}

fn out_of_lane_coord(label: &str, coord: &Coord) -> String {
    format!(
        "out of lane: {} is at coordinate {},{},{}, which this run's lane does not \
         select, so `just build-test-fixtures lane=<this lane>` deliberately did \
         not build it.\n  \
         This is NOT a staleness or missing-fixture verdict: an in-lane fixture \
         that is absent or stale still fails hard.\n  \
         Run the full ladder (`just ci-full`) or unset {RUN_COORDS_ENV} to \
         execute this coordinate.",
        label, coord.0, coord.1, coord.2,
    )
}

fn out_of_lane(row: &Row) -> String {
    // Deliberately NOT phrased as (or routed through) a staleness verdict.
    // Issue 0445's lesson is that an absorbing message must account for itself:
    // this one names the row, its coordinate, and the fact that the build was
    // told to omit it — so a reader can tell "the lane excluded this" from "the
    // build was supposed to produce this and did not".
    format!(
        "out of lane: {} is at coordinate {}, which this run's lane does not \
         select, so `just build-test-fixtures lane=<this lane>` deliberately did \
         not build it.\n  \
         This is NOT a staleness or missing-fixture verdict: an in-lane fixture \
         that is absent or stale still fails hard.\n  \
         Run the full ladder (`just ci-full`) or unset {RUN_COORDS_ENV} to \
         execute this coordinate.",
        row.label(),
        row.coord_str(),
    )
}

/// Skip as `lane` when this run selects NO coordinate of any of `platforms` —
/// issue 1685.
///
/// For a test whose first act is a CAPABILITY probe (a west workspace, a
/// `qemu-system-riscv64`, a PX4 checkout) before it resolves any fixture. The
/// resolver's lane skip never gets a chance there: on a runner without the
/// thing, the probe fires first and reports `capability` — a provisioning gap —
/// for a platform the lane never asked this runner to run. The hosted tier-1
/// job took 81 such skips (54 of them `Zephyr not available`), every one a
/// platform outside what its lane could build, and `check-skip-budget` rightly
/// refused them as undeclared. Asking the lane FIRST turns each into what it
/// is: deselection. A platform the lane DOES select still reaches the probe, so
/// a runner that claims it and lacks it still reports the gap.
///
/// Unnarrowed run (no `NROS_TEST_COORDS`) ⇒ never skips.
pub fn require_platform_in_lane(platforms: &[crate::matrix::PlatformId], what: &str) {
    let Some(coords) = run_coords() else {
        return;
    };
    if let Some(reason) = skip_reason_for_platforms(platforms, what, coords) {
        crate::lane_skip!("{reason}");
    }
}

/// Deselect a test whose host PEER serves one RMW only (the XRCE Agent serves
/// `xrce`) when this run's lane selects no coordinate on that RMW (issue 2548).
///
/// The probe for such a peer runs before the test resolves any fixture, so a
/// lane that holds no coordinate on the RMW never reaches the resolver's lane
/// skip. The tier-1 `threadx_linux` merge shard (`threadx-linux,c,zenoh`)
/// reported 11 Linux XRCE tests as `XRCE Agent not found`, a provisioning gap
/// for coordinates the shard never claimed. A lane that DOES select the RMW
/// still reaches the probe, so a runner that claims it and lacks the peer
/// still fails.
///
/// Unnarrowed run (no `NROS_TEST_COORDS`) ⇒ never skips.
pub fn require_rmw_in_lane(rmw: &str, what: &str) {
    let Some(coords) = run_coords() else {
        return;
    };
    if let Some(reason) = skip_reason_for_rmw(rmw, what, coords) {
        crate::lane_skip!("{reason}");
    }
}

/// The decision behind [`require_rmw_in_lane`], minus the environment.
pub fn skip_reason_for_rmw(rmw: &str, what: &str, coords: &BTreeSet<Coord>) -> Option<String> {
    (!coords.iter().any(|(_, _, r)| r == rmw)).then(|| {
        format!(
            "out of lane: {what} serves the `{rmw}` RMW only, and this run's lane \
             selects no `{rmw}` coordinate, so it is not run (or probed for) here.\n  \
             Run the full ladder (`just ci-full`) or unset {RUN_COORDS_ENV} to execute it."
        )
    })
}

/// [`require_platform_in_lane`] for every platform `just setup <scope>`
/// provisions (`zephyr` owns native_sim, FVP and the Cortex-M QEMU board) — for
/// a probe that is about the SCOPE rather than one board, like a west workspace.
pub fn require_setup_scope_in_lane(scope: &str, what: &str) {
    let platforms: Vec<crate::matrix::PlatformId> = crate::matrix::PlatformId::ALL
        .iter()
        .copied()
        .filter(|p| p.just_module() == scope)
        .collect();
    assert!(
        !platforms.is_empty(),
        "require_setup_scope_in_lane: no platform is provisioned by `just setup {scope}`"
    );
    require_platform_in_lane(&platforms, what);
}

/// Does `coords` hold ANY coordinate on one of `platforms`? THE platform-level
/// lane predicate — [`require_platform_in_lane`], [`platform_admitted`] (the
/// cell-list filter `lane_scope::admits` answers with) and the shared-group
/// fixture resolver all ask it, so there is one spelling of the question.
pub fn platforms_selected(
    platforms: &[crate::matrix::PlatformId],
    coords: &BTreeSet<Coord>,
) -> bool {
    coords.iter().any(|(p, _, _)| {
        crate::matrix::PlatformId::from_fixture_token(p).is_some_and(|id| platforms.contains(&id))
    })
}

/// Is `platform` in THIS run's lane? `true` for an un-narrowed run (no
/// `NROS_TEST_COORDS`) — the same "absent means everything" reading every other
/// lane predicate here gives.
pub fn platform_admitted(platform: crate::matrix::PlatformId) -> bool {
    run_coords().is_none_or(|c| platforms_selected(&[platform], c))
}

/// The decision behind [`require_platform_in_lane`], minus the environment.
pub fn skip_reason_for_platforms(
    platforms: &[crate::matrix::PlatformId],
    what: &str,
    coords: &BTreeSet<Coord>,
) -> Option<String> {
    (!platforms_selected(platforms, coords)).then(|| {
        let names: Vec<String> = platforms.iter().map(|p| format!("{p:?}")).collect();
        format!(
            "out of lane: {what} runs on {}, and this run's lane selects no \
             coordinate on that platform, so it is not run (or probed for) \
             here.\n  Run the full ladder (`just ci-full`) or unset \
             {RUN_COORDS_ENV} to execute it.",
            names.join(" / ")
        )
    })
}

/// Skip when `binary_path` belongs to a manifest row outside this run's lane.
///
/// Called at the fixture-resolution chokepoint, BEFORE the existence check, so
/// a coordinate the lane never built reports as skipped rather than as a
/// missing binary. Returns `Ok(())` — i.e. carry on and apply every existing
/// check — when the run is not narrowed, or the path attributes to no row, or
/// the row is in lane.
pub fn require_in_lane(binary_path: &Path) -> TestResult<()> {
    if let Some(coords) = run_coords()
        && let Some(reason) = skip_reason_for_path(binary_path, coords)
    {
        crate::lane_skip!("{reason}");
    }
    // RFC-0114 D13.1 -- the row this test resolved, as evidence of its board.
    if super::evidence::enabled()
        && let Some(row) =
            attribute_path(binary_path).or_else(|| attribute_group_binary(binary_path))
    {
        super::evidence::record(row);
    }
    Ok(())
}

/// [`require_in_lane`] for a `[[workspace_fixture]]`, attributed by `id`.
pub fn require_workspace_in_lane(fixture_id: &str) -> TestResult<()> {
    if let Some(coords) = run_coords()
        && let Some(reason) = skip_reason_for_workspace_id(fixture_id, coords)
    {
        crate::lane_skip!("{reason}");
    }
    // RFC-0114 D13.1 -- the row this test resolved, as evidence of its board.
    if super::evidence::enabled()
        && let Some(row) = attribute_workspace_id(fixture_id)
    {
        super::evidence::record(row);
    }
    Ok(())
}

/// The whole decision, minus the environment: `Some(reason)` means skip.
///
/// Taking `coords` as an argument (rather than reading [`run_coords`]) is what
/// makes the decision testable in BOTH directions without an env var and a
/// `OnceLock` that latches for the life of the process. The `require_*`
/// wrappers add nothing but the lookup and the panic.
pub fn skip_reason_for_path(binary_path: &Path, coords: &BTreeSet<Coord>) -> Option<String> {
    let row = attribute_path(binary_path).or_else(|| attribute_group_binary(binary_path))?;
    (!is_in_lane(row, coords)).then(|| out_of_lane(row))
}

/// Issue 2112 -- a path INSIDE a shared cargo group dir, attributed by the
/// binary's name to the one row that builds it.
///
/// [`attribute_path`] matches LEAF artifact roots (`<dir>/target`), and a
/// migrated platform's rows build into `build/cargo-fixtures/<slug>/` instead,
/// so a caller holding the resolved group path (`groups::row_resolved_dir`)
/// attributed to nothing and failed closed. The build narrows that row by its
/// coordinate all the same, so an out-of-lane row was omitted by the build and
/// then reported "MISSING for an in-lane coordinate" by the run: tier 2's
/// `lending_freertos_e2e` red, every night from 2026-10-27. Issue 1874 had
/// already found this and answered it inside ONE resolver
/// (`shared_group_lane_check`); this is the same rule at the chokepoint every
/// `require_prebuilt_*` path goes through. Exactly one producing row on the
/// group's platform is an attribution; none or several keeps failing closed.
fn attribute_group_binary(binary_path: &Path) -> Option<&'static Row> {
    attribute_group_binary_in(
        crate::fixtures::groups::manifest_rows(),
        crate::fixtures::groups::group_dir,
        manifest_rows(),
        &project_root(),
        binary_path,
    )
}

/// `attribute_group_binary` over given tables, for tests.
pub fn attribute_group_binary_in<'a>(
    groups: &[crate::fixtures::groups::GroupRow],
    group_dir: impl Fn(&str) -> PathBuf,
    rows: &'a [Row],
    root: &Path,
    binary_path: &Path,
) -> Option<&'a Row> {
    let name = binary_path.file_name()?.to_str()?;
    let group = groups
        .iter()
        .filter(|g| g.shared)
        .find(|g| path_under(binary_path, &group_dir(&g.slug)))?;
    match rows_producing_binary_in(rows, root, &group.platform, name).as_slice() {
        [row] => Some(*row),
        _ => None,
    }
}

/// [`skip_reason_for_path`] for a `[[workspace_fixture]]` id.
pub fn skip_reason_for_workspace_id(fixture_id: &str, coords: &BTreeSet<Coord>) -> Option<String> {
    skip_reason_for_workspace_row(attribute_workspace_id(fixture_id)?, coords)
}

/// [`skip_reason_for_workspace_id`] over a given row, for tests.
///
/// A row with an EMPTY artifact root is never skipped. `coords` drops west
/// rows, so for every row here an empty root means the manifest could not
/// learn where the row builds: a generated cmake image whose build dir the
/// CLI was not there to answer (`fixtures-manifest.py`
/// `derive_cmake_build_dirs`). Such a row is unattributable, and an
/// unattributable row fails closed: it runs, and its resolver refuses.
pub fn skip_reason_for_workspace_row(row: &Row, coords: &BTreeSet<Coord>) -> Option<String> {
    if row.artifact_root.is_empty() {
        return None;
    }
    (!is_in_lane(row, coords)).then(|| out_of_lane(row))
}

// ── What the BUILD recorded, as opposed to what the RUN was told (issue 1016) ─
//
// Everything above answers "is this coordinate in the RUN's lane?", read from
// `NROS_TEST_COORDS`. That is one half of a pair, and the other half is written
// down too: `nros_fixtures_stamp_write` records `lane=` plus one `coord=` line
// per coordinate the fixture BUILD was scoped to.
//
// Nothing in a test process read it, and that is the gap issue 1016 walked
// into. A `just build-test-fixtures lane=tier2` followed by a bare `cargo
// nextest` — which is exactly what CLAUDE.md's own triage advice tells you to
// type when re-running a red cell SOLO — has a narrowed BUILD and an
// un-narrowed RUN. `_require-fixtures` refuses that pairing, but only for
// `just test-all`; a bare nextest never reaches it. So every coordinate the
// lane deliberately skipped resolves, misses or reads stale, and reports a
// verdict about the ARTIFACT for a fact about the LANE.
//
// This is read ONLY on the failure path (see `require_prebuilt_binary_checks`
// and `staleness::stale_error`). It can therefore never turn a fixture that IS
// present and fresh into a skip — the issue-0445 hazard, and the reason it is
// not simply folded into `run_coords`.

/// The lane and coordinate set the last fixture BUILD recorded, or `None`.
///
/// `None` when there is no stamp, when it is a pre-0393 bare timestamp, or when
/// the build was not coordinate-scoped (`lane=all`, `lane=linux` — the latter
/// is module-level and writes no `coord=` lines). "Cannot tell" is `None`, never
/// "nothing was built": absence of evidence must not become evidence.
pub fn recorded_build() -> Option<&'static (String, BTreeSet<Coord>)> {
    static STAMP: OnceLock<Option<(String, BTreeSet<Coord>)>> = OnceLock::new();
    STAMP
        .get_or_init(|| {
            let path = match std::env::var_os("NROS_FIXTURE_STAMP") {
                Some(p) => PathBuf::from(p),
                None => project_root().join("target/nextest/.fixtures-built"),
            };
            let path = if path.is_absolute() {
                path
            } else {
                project_root().join(path)
            };
            parse_stamp(&std::fs::read_to_string(path).ok()?)
        })
        .as_ref()
}

/// Parse a `.fixtures-built` stamp body. Split out so both directions are
/// testable without a build.
pub fn parse_stamp(text: &str) -> Option<(String, BTreeSet<Coord>)> {
    let mut lane = None;
    let mut coords = BTreeSet::new();
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("lane=") {
            lane = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("coord=") {
            let p: Vec<&str> = v.split(',').map(str::trim).collect();
            if p.len() == 3 {
                coords.insert((p[0].to_string(), p[1].to_string(), p[2].to_string()));
            }
        }
    }
    // No `coord=` lines means the build was not coordinate-scoped, so it makes
    // no claim this function can act on.
    (!coords.is_empty()).then(|| (lane.unwrap_or_else(|| "?".to_string()), coords))
}

/// Why the RECORDED fixture build never produced `binary_path`, or `None`.
///
/// Answers only for an artifact this module can place on a coordinate: a west
/// image by its build-dir name, anything else by [`attribute_path`]. An
/// unplaceable path gets `None` — fail closed, exactly as everywhere else here.
pub fn recorded_build_omits(binary_path: &Path) -> Option<String> {
    let (lane, built) = recorded_build()?;
    let coord = coord_of_artifact(binary_path)?;
    if built.contains(&coord) {
        return None;
    }
    Some(format!(
        "the recorded fixture build did NOT build this coordinate: the stamp says \
         lane={lane} ({} coordinate(s)) and this artifact is at {},{},{}.\n  \
         So this is a LANE fact, not a regression and not a staleness result — \
         nothing here ran, and whatever is on disk (if anything) is left over \
         from an earlier, wider build.\n  \
         Narrow the run to match (`just ci matrix`, which exports \
         {RUN_COORDS_ENV}), or widen the build (`just build-test-fixtures`).",
        built.len(),
        coord.0,
        coord.1,
        coord.2,
    ))
}

/// The coordinate an artifact sits at, by whichever route can place it.
fn coord_of_artifact(binary_path: &Path) -> Option<Coord> {
    if let Some(name) = west_build_name(binary_path)
        && let Some(leaf) = west_leaves().iter().find(|l| l.build_name == name)
    {
        return Some(leaf.coord.clone());
    }
    attribute_path(binary_path).map(|r| r.coord.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 2804's negative control: a 3.7-only leaf is off the 4.4 line and
    /// on the 3.7 one, a two-line leaf is on both, and a leaf the table does
    /// not model is never skipped (fail-closed).
    #[test]
    fn a_leaf_off_the_run_line_is_deselected_and_on_it_is_not() {
        let t: BTreeMap<String, Vec<String>> = [
            ("build-nucleo".to_string(), vec!["3.7".to_string()]),
            (
                "build-both".to_string(),
                vec!["3.7".to_string(), "4.4".to_string()],
            ),
        ]
        .into_iter()
        .collect();
        assert!(off_line_reason("build-nucleo", "4.4", &t).is_some());
        assert!(off_line_reason("build-nucleo", "3.7", &t).is_none());
        assert!(off_line_reason("build-both", "4.4", &t).is_none());
        assert!(off_line_reason("build-unmodelled", "4.4", &t).is_none());
    }

    /// #6225: the non-skipping west-leaf scope answers by LINE and by
    /// COORDINATE, and by nothing else. An unscoped run, an in-lane leaf and
    /// an unmodelled leaf all run (`None`), so an in-lane leaf whose build is
    /// missing still reaches the caller's unmet/fail path.
    #[test]
    fn a_west_leaf_is_out_of_lane_by_its_line_or_its_coordinate_only() {
        let leaf = |name: &str, platform: &str| WestLeaf {
            build_name: name.to_string(),
            coord: (platform.to_string(), "c".to_string(), "zenoh".to_string()),
            dir: "examples/zephyr/c/talker".to_string(),
            build_only: false,
        };
        let leaves = [
            leaf("build-c", "zephyr"),
            leaf("build-m", "zephyr-cortex-m"),
        ];
        let lines: BTreeMap<String, Vec<String>> =
            [("build-m".to_string(), vec!["3.7".to_string()])]
                .into_iter()
                .collect();
        let lane: BTreeSet<Coord> = [("zephyr".to_string(), "c".to_string(), "zenoh".to_string())]
            .into_iter()
            .collect();
        let ask = |name: &str, line: &str, coords: Option<&BTreeSet<Coord>>| {
            west_leaf_out_of_lane_within(name, "row", line, &lines, &leaves, coords)
        };
        assert!(ask("build-c", "4.4", Some(&lane)).is_none(), "in lane");
        let out = ask("build-m", "3.7", Some(&lane)).expect("coordinate not selected");
        assert!(
            out.starts_with("out of lane: row is at coordinate zephyr-cortex-m,c,zenoh"),
            "{out}"
        );
        let off = ask("build-m", "4.4", None).expect("off the line, even unscoped");
        assert!(off.contains("Zephyr 3.7 only"), "{off}");
        assert!(
            ask("build-m", "3.7", None).is_none(),
            "an unscoped run selects every coordinate"
        );
        assert!(
            ask("build-unmodelled", "4.4", Some(&lane)).is_none(),
            "unmodelled fails closed"
        );
    }

    /// The live table names the one 3.7-only leaf this tree has, so the
    /// fixture build and the run agree on it.
    #[test]
    fn the_live_table_puts_the_nucleo_leaf_on_3_7_only() {
        let t = west_leaf_lines();
        assert_eq!(
            t.get("build-nucleo-f767zi-c-talker-serial")
                .map(Vec::as_slice),
            Some(&["3.7".to_string()][..]),
            "{t:?}"
        );
        assert!(t.values().all(|l| !l.is_empty()));
    }

    /// Issue 2112 -- a shared-group binary's path, against the shipped
    /// manifest: a binary in a shared group dir attributes to the row that
    /// builds it, so a lane without that row's coordinate skips it instead of
    /// reporting it MISSING. Before the fix this returned `None`. (It was the
    /// lending cell's `loan-copy-sub`, then `logging-smoke-freertos-mps2`,
    /// until phase-531 W7 moved both into workspaces and `freertos` left the
    /// shared platforms; the bare-metal group is the one that keeps Rust
    /// `[[fixture]]` rows.)
    #[test]
    fn a_shared_group_binary_attributes_to_the_row_that_builds_it() {
        let dir = crate::fixtures::groups::group_dir("baremetal")
            .join("thumbv7m-none-eabi/release/logging-smoke-mps2-baremetal");
        let row = attribute_group_binary(&dir)
            .expect("logging-smoke-mps2-baremetal has one producing row");
        assert_eq!(
            row.dir,
            "packages/testing/nros-tests/bins/logging-smoke-mps2-baremetal"
        );

        let c = |p: &str, l: &str, r: &str| (p.to_string(), l.to_string(), r.to_string());
        let tier2: BTreeSet<Coord> = [c("baremetal", "c", "zenoh")].into_iter().collect();
        let why = skip_reason_for_path(&dir, &tier2).expect("out of lane is a skip");
        assert!(
            why.contains("is at coordinate baremetal,rust,zenoh"),
            "{why}"
        );
        let rust: BTreeSet<Coord> = [c("baremetal", "rust", "zenoh")].into_iter().collect();
        assert_eq!(
            skip_reason_for_path(&dir, &rust),
            None,
            "in lane must not skip"
        );
    }

    /// The fail-closed half: no producing row, or a path outside every group.
    #[test]
    fn a_group_binary_no_row_builds_is_not_attributable() {
        let in_group = crate::fixtures::groups::group_dir("baremetal")
            .join("thumbv7m-none-eabi/release/no-such-binary");
        assert!(attribute_group_binary(&in_group).is_none());
        let outside = project_root().join("build/elsewhere/loan-copy-sub");
        assert!(attribute_group_binary(&outside).is_none());
    }

    /// Issue 1685 — the platform-level lane question, both directions. A run
    /// holding only `linux` coordinates deselects a Zephyr test; a run holding a
    /// `zephyr` coordinate must NOT, or a runner that lacks Zephyr while its
    /// lane claims it would launder the provisioning gap into a lane skip.
    #[test]
    fn a_platform_the_lane_does_not_select_is_deselected_and_one_it_does_is_not() {
        use crate::matrix::PlatformId;
        let c = |p: &str| (p.to_string(), "rust".to_string(), "zenoh".to_string());
        let host: BTreeSet<Coord> = [c("linux")].into_iter().collect();
        let rest: BTreeSet<Coord> = [c("zephyr"), c("threadx-linux")].into_iter().collect();
        let zephyr = [PlatformId::ZephyrNativeSim];

        let why = skip_reason_for_platforms(&zephyr, "a Zephyr image", &host)
            .expect("a linux-only lane must deselect a Zephyr test");
        assert!(why.starts_with("out of lane:"), "{why}");
        // Never phrased as a fixture absence (check-skip-budget's FIXTURE_RE)
        // nor as a coordinate the lane selected (its COORD_RE).
        assert!(
            !why.contains("not built") && !why.contains("is at coordinate"),
            "{why}"
        );

        assert_eq!(
            skip_reason_for_platforms(&zephyr, "a Zephyr image", &rest),
            None
        );
        assert_eq!(
            skip_reason_for_platforms(&[PlatformId::Linux], "a host test", &host),
            None
        );
    }

    /// Issue 2548 — the RMW-level lane question, both directions. A lane
    /// holding no `xrce` coordinate deselects a test that needs the XRCE Agent;
    /// a lane holding one on ANY platform must not, or a runner that claims
    /// `xrce` and lacks the Agent would launder the gap into a lane skip.
    #[test]
    fn an_rmw_the_lane_does_not_select_is_deselected_and_one_it_does_is_not() {
        let c = |p: &str, r: &str| (p.to_string(), "c".to_string(), r.to_string());
        let shard: BTreeSet<Coord> = [c("threadx-linux", "zenoh")].into_iter().collect();
        let mixed: BTreeSet<Coord> = [c("threadx-linux", "zenoh"), c("zephyr", "xrce")]
            .into_iter()
            .collect();
        let why = skip_reason_for_rmw("xrce", "the XRCE Agent", &shard)
            .expect("a zenoh-only lane must deselect an XRCE Agent test");
        assert!(why.starts_with("out of lane:"), "{why}");
        assert!(
            !why.contains("not built") && !why.contains("is at coordinate"),
            "{why}"
        );
        assert_eq!(skip_reason_for_rmw("xrce", "the XRCE Agent", &mixed), None);
    }

    #[test]
    fn a_sole_row_leaf_attributes_to_itself() {
        // The round trip, narrowed to what path attribution is still FOR
        // (issue 0517 step 3). Until the column was deleted every row had a
        // distinct artifact root, so any row's own root round-tripped. That
        // property came from `target_dir`, which was a directory invented to
        // carry a row's identity — and identity now travels as a selector or an
        // id, not as a path.
        //
        // A leaf with ONE row still round-trips, and must: the ~24 resolvers
        // that still spell a leaf `target/` inline all name such leaves, and
        // this is what keeps their lane narrowing working.
        let root = project_root();
        let mut per_dir: std::collections::HashMap<&str, usize> = Default::default();
        for row in manifest_rows().iter().filter(|r| r.kind == "fixture") {
            *per_dir.entry(row.dir.as_str()).or_default() += 1;
        }
        let mut wrong = Vec::new();
        for row in manifest_rows().iter().filter(|r| r.kind == "fixture") {
            if per_dir[row.dir.as_str()] > 1 {
                continue;
            }
            let probe = root.join(&row.artifact_root).join("some/binary");
            match attribute_path(&probe) {
                Some(got) if got.artifact_root == row.artifact_root => {}
                Some(got) => wrong.push(format!("{} -> {}", row.label(), got.label())),
                None => wrong.push(format!("{} -> <unattributable>", row.label())),
            }
        }
        assert!(
            wrong.is_empty(),
            "{} sole-row leaf/leaves do not attribute back to themselves:\n  {}",
            wrong.len(),
            wrong.join("\n  ")
        );
    }

    #[test]
    fn a_multi_row_leaf_is_not_attributable_by_path_and_that_is_the_point() {
        // The other half. Several rows of one leaf now share `<dir>/target`, so
        // a path cannot say which — and `attribute_path` fails closed rather
        // than guessing (phase A). Callers for these leaves go through
        // `groups::select_row` and ask the lane about the row's COORDINATE, so
        // no path is presented in the first place.
        //
        // If this ever starts passing, someone has re-introduced a per-variant
        // directory, and the question to ask is what it is carrying that the
        // selector does not.
        let root = project_root();
        let mut per_dir: std::collections::HashMap<&str, Vec<&Row>> = Default::default();
        for row in manifest_rows().iter().filter(|r| r.kind == "fixture") {
            per_dir.entry(row.dir.as_str()).or_default().push(row);
        }
        let multi: Vec<_> = per_dir.values().filter(|v| v.len() > 1).collect();
        assert!(
            !multi.is_empty(),
            "expected leaves with several rows (bins/int32-sink has three)"
        );
        for rows in multi {
            let roots: std::collections::BTreeSet<_> =
                rows.iter().map(|r| r.artifact_root.as_str()).collect();
            if roots.len() > 1 {
                continue; // a leaf whose rows still differ by dir (cmake rows)
            }
            let probe = root.join(rows[0].artifact_root.clone()).join("some/binary");
            let coords: std::collections::BTreeSet<_> = rows.iter().map(|r| &r.coord).collect();
            if coords.len() == 1 {
                continue; // same coordinate: not ambiguous for this question
            }
            assert!(
                attribute_path(&probe).is_none(),
                "{} has {} rows at one root and still attributed to one of them",
                rows[0].dir,
                rows.len()
            );
        }
    }

    #[test]
    fn a_path_outside_every_artifact_root_is_not_attributable() {
        // Fail closed. These are the families built module-level rather than by
        // coordinate; attributing them would be guessing, and guessing here
        // turns "never built" into "skipped" (issue 0445).
        for p in [
            "build/zephyr-workspace-builds/build-ws-c-entry-zenoh/zephyr/zephyr.exe",
            "build/cargo-fixtures/baremetal/thumbv7m-none-eabi/x/y",
            "build/cmake-fixtures/some-id/bin",
            "packages/testing/nros-smoke/target/x/y",
        ] {
            assert!(
                attribute_path(&project_root().join(p)).is_none(),
                "{p} must not attribute to a manifest row"
            );
        }
    }

    #[test]
    fn containment_is_component_wise_not_textual() {
        // The falsifiable form: synthetic paths where the two rules DISAGREE.
        // Against the real manifest they do not, because longest-match happens
        // to pick the right row anyway — so a test driven by `attribute_path`
        // alone would pass under a textual rule and gate nothing.
        let t = Path::new("examples/x/target");
        assert!(path_under(Path::new("examples/x/target/rel/bin"), t));
        assert!(
            !path_under(Path::new("examples/x/target-zenoh/rel/bin"), t),
            "`target` must not swallow `target-zenoh`: that is a different row at \
             a different coordinate (and if its row is skip_build, no row at all)"
        );
        assert!(!path_under(Path::new("examples/xy/target/bin"), t));
        assert!(path_under(t, t), "a dir contains itself");
        assert!(!path_under(Path::new("examples/x"), t));
    }

    #[test]
    fn artifact_roots_are_pairwise_unnested() {
        // No row's artifact root may sit INSIDE another's. Nesting is still
        // forbidden after issue 0517 step 3, and for the original reason: a
        // nested root makes longest-match pick a row that did not produce the
        // artifact, silently.
        //
        // SHARING a root is now allowed and expected — several rows of one leaf
        // all answer `<dir>/target` since the `target_dir` column was deleted.
        // Those are told apart by selector, and `attribute_path` fails closed on
        // them (see `a_multi_row_leaf_is_not_attributable_by_path_and_that_is_
        // the_point`). Equality is therefore skipped here; containment is not.
        let roots: Vec<&Row> = manifest_rows()
            .iter()
            .filter(|r| r.kind == "fixture")
            .collect();
        let mut bad = Vec::new();
        for a in &roots {
            for b in &roots {
                if std::ptr::eq(*a, *b) {
                    continue;
                }
                if a.artifact_root == b.artifact_root {
                    continue;
                }
                if path_under(Path::new(&a.artifact_root), Path::new(&b.artifact_root)) {
                    bad.push(format!(
                        "{} ({}) is inside {} ({})",
                        a.label(),
                        a.artifact_root,
                        b.label(),
                        b.artifact_root
                    ));
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{} nested artifact root(s):\n  {}",
            bad.len(),
            bad.join("\n  ")
        );
    }

    #[test]
    fn two_coordinates_at_one_artifact_root_are_not_attributable() {
        // issue 0517 — the twin of `groups::two_groups_at_one_artifact_root_do_
        // not_redirect`, and the same synthetic-input argument: today 0
        // `kind = "fixture"` roots are shared by more than one row (the
        // `artifact_roots_are_pairwise_unnested` gate above holds it), so the
        // real manifest cannot exercise the tie.
        //
        // What a wrong answer costs here is not a missing file. `attribute_path`
        // decides whether a cell is IN LANE, so the wrong row's coordinate either
        // skips a test that should have run — a false green, issue 0445's shape —
        // or hard-fails one the lane deliberately never built.
        let row = |root: &str, rmw: &str| Row {
            kind: "fixture".into(),
            coord: ("linux".into(), "rust".into(), rmw.into()),
            dir: "examples/linux/rust/talker".into(),
            id: String::new(),
            artifact_root: root.into(),
            serves: Vec::new(),
        };
        let bin = Path::new("examples/linux/rust/talker/target/x/talker");

        let tie = vec![
            row("examples/linux/rust/talker/target", "zenoh"),
            row("examples/linux/rust/talker/target", "xrce"),
        ];
        assert!(
            attribute_path_in(&tie, bin).is_none(),
            "two coordinates at one root must be unattributable; the caller's \
             contract for None is `do not skip`, so this fails loudly"
        );

        // Same root, SAME coordinate: not ambiguous. The coordinate IS the
        // answer, and both rows give it.
        let same = vec![
            row("examples/linux/rust/talker/target", "zenoh"),
            row("examples/linux/rust/talker/target", "zenoh"),
        ];
        assert_eq!(
            attribute_path_in(&same, bin).map(|r| r.coord_str()),
            Some("linux,rust,zenoh".to_string())
        );

        // A longer match still wins outright, and clears an earlier tie.
        let mut deeper = tie.clone();
        deeper.push(row("examples/linux/rust/talker/target/x", "cyclonedds"));
        assert_eq!(
            attribute_path_in(&deeper, bin).map(|r| r.coord_str()),
            Some("linux,rust,cyclonedds".to_string()),
            "the deeper root is unambiguous — a tie among SHORTER roots must not \
             make longest-match give up"
        );

        // A workspace row sharing the root is not a tie: those are attributed by
        // `id` and skipped here. Three real rows do share a root today
        // (examples/workspaces/{mixed,features,safety}) and must stay harmless.
        let mut ws = vec![row("examples/linux/rust/talker/target", "zenoh")];
        ws.push(Row {
            kind: "workspace_fixture".into(),
            ..row("examples/linux/rust/talker/target", "xrce")
        });
        assert_eq!(
            attribute_path_in(&ws, bin).map(|r| r.coord_str()),
            Some("linux,rust,zenoh".to_string())
        );
    }

    /// A generated cmake row whose build dir the manifest could not learn (no
    /// fresh CLI: an empty root) is never skipped, even out of lane, while the
    /// same row with a known root is.
    #[test]
    fn a_row_with_an_unknown_build_dir_is_never_skipped() {
        let c = |p: &str, l: &str| (p.to_string(), l.to_string(), "zenoh".to_string());
        let mut row = Row {
            kind: "workspace_fixture".into(),
            coord: c("freertos", "cpp"),
            dir: "examples/workspaces/cpp".into(),
            id: "cpp-row".into(),
            artifact_root: "examples/workspaces/cpp/build/x/cmake".into(),
            serves: Vec::new(),
        };
        let lane: BTreeSet<Coord> = [c("linux", "rust")].into_iter().collect();
        assert!(skip_reason_for_workspace_row(&row, &lane).is_some());
        row.artifact_root = String::new();
        assert_eq!(skip_reason_for_workspace_row(&row, &lane), None);
    }

    /// Issue 2139 — a row is in a lane through a coordinate it SERVES, and
    /// only through one: the observer of an RTOS cell must resolve when that
    /// cell's coordinate is selected, and stay out of a lane that selects none
    /// of them.
    #[test]
    fn a_served_coordinate_puts_a_peer_row_in_lane() {
        let c = |p: &str, l: &str| (p.to_string(), l.to_string(), "zenoh".to_string());
        let row = Row {
            kind: "workspace_fixture".into(),
            coord: c("linux", "c"),
            dir: "examples/workspaces/c".into(),
            id: "observer".into(),
            artifact_root: String::new(),
            serves: parse_serves("zephyr,mixed,zenoh;nuttx,c,zenoh"),
        };
        let lane = |cs: &[Coord]| cs.iter().cloned().collect::<BTreeSet<Coord>>();
        assert!(
            is_in_lane(&row, &lane(&[c("linux", "c")])),
            "own coordinate"
        );
        assert!(
            is_in_lane(&row, &lane(&[c("zephyr", "mixed")])),
            "served coordinate"
        );
        assert!(
            !is_in_lane(&row, &lane(&[c("zephyr", "c"), c("linux", "rust")])),
            "neither its own nor a served coordinate"
        );
        assert!(parse_serves("").is_empty());
    }

    #[test]
    #[should_panic(expected = "refusing to narrow the run to nothing")]
    fn an_empty_coordinate_file_is_refused_not_read_as_no_narrowing() {
        // The dangerous silent reading: an empty file means "nothing is in
        // lane", so EVERY fixture skips and the suite reports green having run
        // nothing. `_coords_for` in fixtures-manifest.py refuses the same thing
        // for the same reason.
        parse_coords("\n# only a comment\n\n", "<test>");
    }

    #[test]
    fn a_coordinate_file_parses_to_row_coord_spelling() {
        let coords = parse_coords("linux,rust,zenoh\n# c\n nuttx,c,zenoh \n", "<test>");
        assert!(coords.contains(&("linux".to_string(), "rust".to_string(), "zenoh".to_string())));
        assert!(coords.contains(&("nuttx".to_string(), "c".to_string(), "zenoh".to_string())));
        assert_eq!(coords.len(), 2);
    }

    /// A west leaf's coordinate is READ from the record, never re-derived — issue 1016.
    ///
    /// The record below is deliberately self-contradictory: its BOARD is
    /// `mps2_an385` and its rmw LABEL is `default`, the two inputs the old
    /// derivation special-cased, while its `coord` column says
    /// `zephyr,rust,xrce`. Anything that computes the triple from board+label
    /// answers `("zephyr-cortex-m", "rust", "zenoh")` here; only reading the
    /// column gives the manifest's answer.
    ///
    /// That is the property, not a formatting detail: this side is the RUN's
    /// skip predicate and `fixtures-manifest.py --coords-from` is the BUILD's.
    /// A leaf the two disagree about is one the lane omits and the run demands,
    /// which surfaces as `BuildFailed("Zephyr fixture is STALE …")` — the
    /// verdict issue 0968 read six times as a failure.
    #[test]
    fn a_west_leaf_takes_its_coordinate_from_the_manifest_not_from_its_board() {
        let leaf = parse_west_leaf(&west_leaf_record(&[
            ("board", "mps2_an385"), // the old platform special case
            ("lang", "rust"),
            ("rmw", "default"), // rmw LABEL — the old rmw special case
            ("dir", "examples/zephyr/rust/talker"),
            ("build_name", "build-rust-talker-xrce"),
            ("coord", "zephyr,rust,xrce"), // …and what `row_coord` actually says
        ]));
        assert_eq!(
            leaf.coord,
            ("zephyr".to_string(), "rust".to_string(), "xrce".to_string()),
            "the coordinate must come from the record's `coord` column; a \
             board-derived answer would be (zephyr-cortex-m, rust, zenoh)"
        );
        assert_eq!(leaf.build_name, "build-rust-talker-xrce");
        assert_eq!(leaf.dir, "examples/zephyr/rust/talker");
    }

    /// A record in the real layout with the named columns set, the rest empty.
    fn west_leaf_record(set: &[(&str, &str)]) -> String {
        west_leaf_fields()
            .iter()
            .map(|n| set.iter().find(|(k, _)| k == n).map_or("", |(_, v)| *v))
            .collect::<Vec<_>>()
            .join("\x1f")
    }

    #[test]
    #[should_panic(expected = "unexpected `west-leaves` record shape")]
    fn a_west_leaf_record_of_the_wrong_width_is_refused() {
        // The emitter and this reader drifting apart silently would shift every
        // column; both prior appends were caught by this assertion.
        let width = west_leaf_fields().len();
        parse_west_leaf(&vec![""; width - 1].join("\x1f"));
    }

    /// A build-only leaf is refused by the run side, and an ordinary one is
    /// not: the invariant that keeps a leaf with no isolation values (one that
    /// dials the image's default router) out of every runtime cell.
    #[test]
    fn a_build_only_west_leaf_is_refused_at_run_time() {
        let leaf = |name: &str, build_only: &str| {
            parse_west_leaf(&west_leaf_record(&[
                ("build_name", name),
                ("coord", "zephyr,rust,zenoh"),
                ("build_only", build_only),
            ]))
        };
        let leaves = vec![
            leaf("build-board-example-x-talker", "1"),
            leaf("build-rust-talker-zenoh", ""),
        ];
        assert!(leaves[0].build_only && !leaves[1].build_only);
        let refused = refuse_build_only_leaf("build-board-example-x-talker", &leaves);
        assert!(
            matches!(&refused, Err(crate::TestError::BuildFailed(m)) if m.contains("build-only")),
            "a build-only leaf must be refused, got {refused:?}"
        );
        assert!(refuse_build_only_leaf("build-rust-talker-zenoh", &leaves).is_ok());
        assert!(refuse_build_only_leaf("build-no-such-leaf", &leaves).is_ok());
    }

    /// The refusal is WIRED: the chokepoint every west resolver reaches
    /// refuses a real build-only leaf, in or out of a scoped run.
    #[test]
    fn the_west_resolver_chokepoint_refuses_a_build_only_leaf() {
        let got = require_west_leaf_in_lane("build-board-example-zephyr-talker", "self-test");
        assert!(
            matches!(&got, Err(crate::TestError::BuildFailed(m)) if m.contains("build-only")),
            "require_west_leaf_in_lane must refuse a build-only leaf, got {got:?}"
        );
    }

    /// Every derived board-example west leaf in the real manifest is build-only.
    #[test]
    fn every_board_example_west_leaf_is_build_only() {
        let examples: Vec<&WestLeaf> = west_leaves()
            .iter()
            .filter(|l| l.build_name.starts_with("build-board-example-"))
            .collect();
        assert!(
            !examples.is_empty(),
            "no board-example west leaf: the check is vacuous"
        );
        for l in examples {
            assert!(
                l.build_only,
                "board-example leaf {} is not build-only",
                l.build_name
            );
        }
    }

    #[test]
    fn an_unnarrowed_run_reads_no_manifest_and_skips_nothing() {
        // The zero-cost property: with no lane coords the resolver must not
        // even consult the manifest, and must never skip.
        if std::env::var_os(RUN_COORDS_ENV).is_some() {
            return; // this process IS narrowed; the property is untestable here
        }
        assert!(run_coords().is_none());
        assert!(
            require_in_lane(&project_root().join("examples/linux/rust/talker/target/x/talker"))
                .is_ok()
        );
        assert!(require_workspace_in_lane("workspace-rust-native").is_ok());
    }

    // ── issue 1016 — what the BUILD recorded ────────────────────────────────

    #[test]
    fn a_stamp_without_coordinates_makes_no_claim() {
        // `lane=all` and `lane=linux` write no `coord=` lines. Reading either
        // as "nothing was built" would turn every fixture into a lane skip.
        assert!(parse_stamp("lane=all\nbuilt_at=x\n").is_none());
        assert!(parse_stamp("").is_none());
        // A pre-0393 bare timestamp: no `lane=`, no coordinates.
        assert!(parse_stamp("2026-09-06T00:00:00Z\n").is_none());
    }

    #[test]
    fn a_coordinate_scoped_stamp_reads_back_its_lane_and_cover() {
        let (lane, coords) =
            parse_stamp("# comment\nlane=tier2\ncoord=zephyr,cpp,xrce\ncoord=linux,rust,zenoh\n")
                .expect("a stamp with coordinates makes a claim");
        assert_eq!(lane, "tier2");
        assert_eq!(coords.len(), 2);
        assert!(coords.contains(&("zephyr".to_string(), "cpp".to_string(), "xrce".to_string())));
    }

    /// The issue-1016 reading, on the exact coordinates it was measured at.
    ///
    /// `lane-coords tier2` selects `zephyr,cpp,xrce` and nothing else under
    /// `zephyr`, so `build-ws-c-listener-xrce` is an image that lane deliberately
    /// does not build — and the verdict the reporter saw said only "STALE".
    #[test]
    fn a_west_image_outside_the_recorded_cover_is_named_as_such() {
        let root = project_root();
        let in_cover = root.join("zephyr-workspace/build-ws-cpp-listener-xrce/zephyr/zephyr.exe");
        let out_of_cover = root.join("zephyr-workspace/build-ws-c-listener-xrce/zephyr/zephyr.exe");

        let (_, built) = parse_stamp("lane=tier2\ncoord=zephyr,cpp,xrce\n").expect("stamp");
        let placed = |p: &Path| coord_of_artifact(p).expect("a west image is placeable");
        assert!(
            built.contains(&placed(&in_cover)),
            "the cover's own coordinate must read as built"
        );
        assert!(
            !built.contains(&placed(&out_of_cover)),
            "zephyr,c,xrce is outside tier 2's cover — that is the measurement \
             issue 1016 rests on"
        );
    }

    #[test]
    fn an_unplaceable_path_makes_no_claim_either() {
        // Fail closed, like every other arm here: a path no table can place
        // must never be reported as "the lane did not build it".
        assert!(coord_of_artifact(Path::new("/nowhere/at/all/bin")).is_none());
    }
}
