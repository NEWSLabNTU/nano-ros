//! Every image a fixture lane built and that wrote real-time levels renders
//! all four `nros rt` views: `table`, `levels`, `util` and `report`.
//!
//! The views are tested elsewhere over synthetic levels and over one bake
//! fixture's real levels. This test runs them over every image the tree
//! builds, which is where a level shape nobody wrote a synthetic case for
//! turns up.
//!
//! Which images: the level files (`nros/rt/<image>.<level>.json`) under the
//! build of every `examples/fixtures.toml` row in the run's lane, found by
//! walking the build, never from a list in this file. A built row whose build
//! holds no levels is printed by name with the reason when it is known, so an
//! image that ought to write levels and does not is visible rather than
//! silently absent.
//!
//! What passes, per image: each view exits 0 and prints something; the JSON
//! form of `table`, `levels` and `util` parses with the views' format
//! version; `report` writes a non-empty page. A cell reading `unstated` or
//! `refused` is fine. A level marked pending (the last build stopped before the
//! compiler ran) fails, because it does not describe the image as built.
//!
//! This test builds nothing (AGENTS.md "No compilation inside tests") and
//! writes nothing into a build: the report goes to a temporary directory. A row
//! outside the run's lane is skipped; an in-lane row whose build is absent is
//! an UNMET precondition.
//!
//! Run with: `cargo nextest run -p nros-tests --test rt_views_every_image`

// RFC-0151 D10; the acceptance of #6327, tracked as #6662. The macro road
// writes no levels yet (#6645), so its rows land in the "no levels" list.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

use nros_rt_driver::{Emit, LevelsTo};
use nros_tests::{fixtures, project_root};

/// Directories a build writes in bulk and never puts levels in: the same rule
/// `nros rt` walks a build directory by, so this finds what the views find.
fn skipped(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with("target")
        || matches!(name, "CMakeFiles" | "_deps" | "node_modules")
}

/// One image's levels: the `nros/rt` directory they sit in, keyed by image.
type Found = BTreeMap<(PathBuf, String), BTreeSet<&'static str>>;

/// Every level file in an `nros/rt` directory under `dir`, by (rt dir, image).
fn walk(dir: &Path, out: &mut Found) {
    // treewalk-exempt: build output is the subject — level files are written
    // into a build dir's `nros/rt`, so the walk must descend `build*/`; it
    // still skips `target*/` and the cmake/vendor dirs (`skipped`).
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let in_rt = dir.file_name().is_some_and(|n| n == "rt")
        && dir
            .parent()
            .and_then(Path::file_name)
            .is_some_and(|n| n == "nros");
    for entry in entries.filter_map(Result::ok) {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if ft.is_dir() {
            if !skipped(name) {
                walk(&entry.path(), out);
            }
        } else if in_rt
            && ft.is_file()
            && let Some((image, level)) = Emit::parse_file_name(name)
        {
            out.entry((dir.to_path_buf(), image.to_string()))
                .or_default()
                .insert(level.name());
        }
    }
}

/// `nros <args>`: stdout and stderr, or the failure text.
fn nros(cli: &Path, args: &[&str]) -> Result<(String, String), String> {
    let out = Command::new(cli)
        .args(args)
        .output()
        .map_err(|e| format!("spawn `nros {}`: {e}", args.join(" ")))?;
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
    if out.status.success() {
        Ok((stdout, stderr))
    } else {
        Err(format!(
            "`nros {}` exited {}: {}",
            args.join(" "),
            out.status,
            stderr.trim()
        ))
    }
}

/// The four views of one image, or what went wrong with each.
fn render_all(cli: &Path, rt_dir: &Path, image: &str, levels: &BTreeSet<&str>) -> Vec<String> {
    let mut problems = Vec::new();
    let missing: Vec<&str> = Emit::ALL
        .iter()
        .map(|e| e.name())
        .filter(|n| !levels.contains(n))
        .collect();
    if !missing.is_empty() {
        problems.push(format!(
            "has no {} level (it has {})",
            missing.join(", "),
            levels.iter().copied().collect::<Vec<_>>().join(", ")
        ));
        return problems;
    }
    if rt_dir.join(LevelsTo::pending_file_name(image)).exists() {
        problems.push(
            "its levels are marked pending: the last build of it stopped before the \
             real-time compiler ran, so they describe an earlier build"
                .to_string(),
        );
    }
    // `nros/rt` sits in the build directory the views are pointed at.
    let build = rt_dir
        .parent()
        .and_then(Path::parent)
        .expect("an nros/rt directory has a grandparent");
    let build = build.to_string_lossy();
    for view in ["table", "levels", "util"] {
        match nros(cli, &["rt", view, image, "--build-dir", &build]) {
            Ok((text, _)) if text.trim().is_empty() => {
                problems.push(format!("`nros rt {view}` printed nothing"));
            }
            Ok(_) => {}
            Err(e) => problems.push(e),
        }
        match nros(cli, &["rt", view, image, "--build-dir", &build, "--json"]) {
            Ok((json, _)) => match serde_json::from_str::<serde_json::Value>(&json) {
                Ok(v) if v["version"].as_u64() == Some(u64::from(nros_rt_views::VIEWS_VERSION)) => {
                }
                Ok(v) => problems.push(format!(
                    "`nros rt {view} --json` has version {}, and the views write {}",
                    v["version"],
                    nros_rt_views::VIEWS_VERSION
                )),
                Err(e) => problems.push(format!("`nros rt {view} --json` is not JSON: {e}")),
            },
            Err(e) => problems.push(e),
        }
    }
    let tmp = tempfile::tempdir().expect("a temporary directory");
    let page = tmp.path().join(format!("{image}.report.html"));
    match nros(
        cli,
        &[
            "rt",
            "report",
            image,
            "--build-dir",
            &build,
            "--out",
            &page.to_string_lossy(),
        ],
    ) {
        Ok(_) => match std::fs::metadata(&page) {
            Ok(m) if m.len() > 0 => {}
            Ok(_) => problems.push(format!(
                "`nros rt report` wrote an empty {}",
                page.display()
            )),
            Err(e) => problems.push(format!("`nros rt report` wrote no {}: {e}", page.display())),
        },
        Err(e) => problems.push(e),
    }
    problems
}

/// Why a CMake or Zephyr build holds no levels: those roads write them for
/// every entry that derives a schedule, so its image states no contracts.
const NO_CONTRACTS: &str = "its entry derives no schedule (no contracts)";

/// Why a cargo build holds no levels when nothing else explains it: an image
/// `nros::main!` builds has none, because a proc macro has no build directory.
const CARGO_ROAD: &str = "built by cargo, whose `nros::main!` road writes no levels yet, \
                          or its entry derives no schedule (no contracts)";

/// Where one in-lane row's build is, and the directory its levels are found
/// under.
enum Located {
    Built {
        label: String,
        walk_root: PathBuf,
        /// Why a build of this road may hold no levels.
        none_because: &'static str,
    },
    OutOfLane(String),
    Unmet(String),
}

/// A row of `examples/fixtures.toml`, located.
fn locate(fixture: &toml::Value) -> Located {
    let s = |k: &str| fixture.get(k).and_then(toml::Value::as_str).unwrap_or("");
    let id = s("id");
    let dir = s("dir");
    let label = if id.is_empty() { dir } else { id }.to_string();
    // A west row is scoped and found by its build dir, as every west resolver
    // is; `manifest_rows()` drops west rows.
    let west = if s("west_build_name").is_empty() {
        None
    } else {
        Some(s("west_build_name"))
    };
    if let Some(build_name) = west {
        if let Some(why) = fixtures::lane::west_leaf_out_of_lane(build_name, &label) {
            return Located::OutOfLane(why.lines().next().unwrap_or(&why).to_string());
        }
        let build = nros_tests::zephyr::zephyr_build_root().join(build_name);
        let zephyr = build.join("zephyr");
        let exe = zephyr.join("zephyr.exe");
        if !exe.is_file() && !zephyr.join("zephyr.elf").is_file() {
            if let Some(why) = fixtures::lane::recorded_build_omits(&exe) {
                return Located::OutOfLane(format!(
                    "{label}: {}",
                    why.lines().next().unwrap_or(&why)
                ));
            }
            return Located::Unmet(format!(
                "{label}: west leaf {build_name} is not built here ({} is absent)",
                zephyr.display()
            ));
        }
        return Located::Built {
            label,
            walk_root: build,
            none_because: NO_CONTRACTS,
        };
    }
    let row = fixtures::lane::manifest_rows().iter().find(|r| {
        if id.is_empty() {
            r.id.is_empty() && r.dir == dir && fixture_coord_matches(fixture, r)
        } else {
            r.id == id
        }
    });
    let Some(row) = row else {
        return Located::Unmet(format!(
            "{label}: `fixtures-manifest.py coords` lists no buildable row for it"
        ));
    };
    if let Some(coords) = fixtures::lane::run_coords()
        && !fixtures::lane::is_in_lane(row, coords)
    {
        return Located::OutOfLane(format!("{label} ({})", row.coord_str()));
    }
    let root = project_root();
    // A cmake build dir is the row's own; a cargo `target*` dir holds no levels
    // (the walk skips it), so a cargo row's levels are looked for in its
    // directory, where `nros build` and the system bake write theirs.
    let artifact = Path::new(&row.artifact_root);
    let cargo = artifact
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with("target"));
    if row.artifact_root.is_empty() {
        return Located::Unmet(format!(
            "{label}: the manifest could not name its build dir (`just setup-cli`)"
        ));
    }
    // A cargo row of a platform that shares a target dir lands in its group's
    // dir, not in `artifact_root`; ask the group table where it really is.
    let built_at = if cargo {
        fixtures::groups::manifest_rows()
            .iter()
            .find(|g| g.artifact_root == row.artifact_root && g.dir == row.dir)
            .map(fixtures::groups::row_resolved_dir)
            .unwrap_or_else(|| root.join(artifact))
    } else {
        root.join(artifact)
    };
    if !built_at.exists() {
        return Located::Unmet(format!(
            "{label}: not built here ({} is absent; `just build-test-fixtures` for its lane)",
            built_at.display()
        ));
    }
    let (walk_root, none_because) = if cargo {
        (root.join(&row.dir), CARGO_ROAD)
    } else {
        (root.join(artifact), NO_CONTRACTS)
    };
    Located::Built {
        label,
        walk_root,
        none_because,
    }
}

/// A plain row is known by its dir, which rows of different coordinates share.
fn fixture_coord_matches(fixture: &toml::Value, row: &fixtures::lane::Row) -> bool {
    let s = |k: &str| fixture.get(k).and_then(toml::Value::as_str);
    s("platform").is_none_or(|p| p == row.coord.0)
        && s("lang").is_none_or(|l| l == row.coord.1)
        && s("rmw").is_none_or(|r| r == row.coord.2)
}

fn fixture_rows() -> Vec<toml::Value> {
    let path = project_root().join("examples/fixtures.toml");
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let doc: toml::Value =
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    ["workspace_fixture", "fixture"]
        .iter()
        .filter_map(|t| doc.get(*t).and_then(toml::Value::as_array))
        .flatten()
        .cloned()
        .collect()
}

#[test]
fn every_built_image_renders_the_four_rt_views() {
    let mut skipped = Vec::new();
    let mut unmet = Vec::new();
    // Rows that share a build are walked once; an image found from two rows
    // is one image.
    let mut walked: BTreeMap<PathBuf, (Vec<String>, &'static str)> = BTreeMap::new();
    for fixture in fixture_rows() {
        match locate(&fixture) {
            Located::Built {
                label,
                walk_root,
                none_because,
            } => {
                let e = walked
                    .entry(walk_root)
                    .or_insert((Vec::new(), none_because));
                e.0.push(label);
            }
            Located::OutOfLane(why) => skipped.push(why),
            Located::Unmet(why) => unmet.push(why),
        }
    }
    let mut found = Found::new();
    let mut without_levels = Vec::new();
    for (walk_root, (labels, none_because)) in &walked {
        // Judged by this root's own walk: a root whose images another row
        // already found still has levels.
        let mut here = Found::new();
        walk(walk_root, &mut here);
        if here.is_empty() {
            without_levels.push(format!(
                "{}: {none_because} ({})",
                labels.join(", "),
                walk_root.display()
            ));
        }
        found.extend(here);
    }
    let Some(cli) = nros_tests::nros_cli_bin_path() else {
        nros_tests::unmet!("the nros CLI is not built (`just setup-cli`, `source ./activate.sh`)");
    };
    if !without_levels.is_empty() {
        eprintln!(
            "rt-views: {} built row(s) wrote no real-time levels:\n  {}",
            without_levels.len(),
            without_levels.join("\n  ")
        );
    }
    let mut fail = Vec::new();
    for ((rt_dir, image), levels) in &found {
        let problems = render_all(&cli, rt_dir, image, levels);
        if problems.is_empty() {
            eprintln!("  ok  {image} ({})", rt_dir.display());
        } else {
            fail.push(format!(
                "{image} ({}):\n      {}",
                rt_dir.display(),
                problems.join("\n      ")
            ));
        }
    }
    eprintln!(
        "rt-views: {} image(s) rendered, {} failed, {} row(s) without levels, {} out of lane",
        found.len() - fail.len(),
        fail.len(),
        without_levels.len(),
        skipped.len()
    );
    if !fail.is_empty() {
        let mut msg = fail.join("\n  ");
        if !unmet.is_empty() {
            msg.push_str(&format!("\n  (also unmet: {})", unmet.join("; ")));
        }
        panic!("an image's levels do not render through every `nros rt` view:\n  {msg}");
    }
    if !unmet.is_empty() {
        nros_tests::unmet!("{}", unmet.join("\n  "));
    }
    if walked.is_empty() {
        nros_tests::lane_skip!("every fixture row is outside this run's lane");
    }
    assert!(
        !found.is_empty(),
        "no built image in this lane wrote real-time levels, so no view was checked; \
         {} built row(s) were walked",
        walked.len()
    );
}

#[test]
fn the_walk_finds_level_files_where_the_views_look_and_nowhere_else() {
    let tmp = tempfile::tempdir().expect("a temporary directory");
    let put = |rel: &str| {
        let p = tmp.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, "{}").unwrap();
    };
    put("build/a/nros/rt/img.tir.json");
    put("build/a/nros/rt/img.dir.json");
    put("build/a/nros/rt/img.report.html");
    put("build/a/nros/rt/img.pending");
    // Not an `nros/rt` directory, or one the views never walk into.
    put("build/b/rt/other.tir.json");
    put("target/x/nros/rt/cargo.tir.json");
    put("build/CMakeFiles/nros/rt/cm.tir.json");
    let mut found = Found::new();
    walk(tmp.path(), &mut found);
    let keys: Vec<_> = found.keys().map(|(_, image)| image.as_str()).collect();
    assert_eq!(keys, ["img"], "{found:?}");
    let levels: Vec<_> = found.values().next().unwrap().iter().copied().collect();
    assert_eq!(levels, ["dir", "tir"]);
}
