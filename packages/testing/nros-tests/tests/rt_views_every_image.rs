//! Every image a fixture lane built and that wrote real-time levels renders
//! all four `nros rt` views: `table`, `levels`, `util` and `report`.
//!
//! The views are tested elsewhere over synthetic levels and over one bake
//! fixture's real levels. This test runs them over every image the tree
//! builds, which is where a level shape nobody wrote a synthetic case for
//! turns up.
//!
//! Which images: the entries the build stage RECORDED. Every configure that
//! includes nano_ros writes `<build>/nros/rt-record.txt`, one line per entry
//! naming the directory its levels go to and the image they are written
//! under; this test reads that record for every `examples/fixtures.toml` row in
//! the run's lane and looks only where it points. It never walks a build for
//! level files and never takes a list from this file. A recorded entry with no
//! levels is printed by name with the reason, so an image that ought to write
//! levels and does not is visible rather than silently absent.
//!
//! What passes, per image: each view exits 0 and prints something; the JSON
//! form of `table`, `levels` and `util` parses with the views' format
//! version; `report` writes a non-empty page. A cell reading `unstated` or
//! `refused` is fine. A level marked pending (the last build stopped before the
//! compiler ran) fails, because it does not describe the image as built. A
//! built CMake or Zephyr row with NO record fails too: it was built by a
//! nano-ros that did not record its levels, so nothing here can say whether it
//! wrote any.
//!
//! This test builds nothing (AGENTS.md "No compilation inside tests") and
//! writes nothing into a build: the report goes to a temporary directory. A row
//! outside the run's lane is skipped; an in-lane row whose build is absent is
//! an UNMET precondition.
//!
//! Run with: `cargo nextest run -p nros-tests --test rt_views_every_image`

// RFC-0151 D10; the acceptance of #6327, tracked as #6662. The record is
// written by cmake/NanoRosRtRecord.cmake. The macro road writes no levels
// yet (#6645), so its rows land in the "no levels" list without a record.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use nros_rt_driver::{Emit, LevelsTo};
use nros_tests::{fixtures, project_root};

/// Where a CMake or Zephyr build records its entries' levels.
const RECORD: &str = "nros/rt-record.txt";

/// How long one image's seven `nros rt` calls may take. Unloaded they take
/// well under a second; this is room for a fully loaded runner, and an image
/// over it is named in the failure with its time.
const PER_IMAGE: Duration = Duration::from_secs(30);

/// The most images rendered at once. Each render is seven short CLI spawns,
/// so a few in parallel use the host without crowding the tests beside it.
const MAX_WORKERS: usize = 8;

/// How many images render at once, for `images` to render.
fn workers(images: usize, parallelism: usize) -> usize {
    parallelism.clamp(1, MAX_WORKERS).min(images).max(1)
}

/// What the whole render may take: one [`PER_IMAGE`] per round of `workers`
/// images. The budget grows with the lane's image count, so the biggest lane
/// is held to the same per-image rate as the smallest. The nextest override
/// for this binary is only a backstop above it.
fn budget(images: usize, workers: usize) -> Duration {
    // At least one round: spawning the workers and finding nothing to do
    // takes time too, and a lane with no images must not fail on it.
    let rounds = images.div_ceil(workers.max(1)).max(1);
    PER_IMAGE * u32::try_from(rounds).unwrap_or(u32::MAX)
}

/// What is wrong with an image's render time, if anything.
fn slow(image: &str, took: Duration) -> Option<String> {
    (took > PER_IMAGE).then(|| {
        format!(
            "{image}: its four views took {:.1} s, over the {} s an image may take",
            took.as_secs_f64(),
            PER_IMAGE.as_secs()
        )
    })
}

/// One recorded entry: the directory its levels go to, and its image name.
type Entry = (PathBuf, String);

/// The entries `<build>/nros/rt-record.txt` lists, or why there are none to
/// read. An absent record is an error, never an empty list.
fn read_record(build: &Path) -> Result<Vec<Entry>, String> {
    let path = build.join(RECORD);
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!(
            "{} is unreadable ({e}): this build predates the levels record, or its \
             configure did not include nano_ros; rebuild it",
            path.display()
        )
    })?;
    let mut entries = Vec::new();
    for line in text.lines() {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((dir, image)) = line.split_once('\t') else {
            return Err(format!("{}: malformed line {line:?}", path.display()));
        };
        entries.push((PathBuf::from(dir), image.to_string()));
    }
    Ok(entries)
}

/// The levels an entry's directory holds for its image.
fn levels_of((dir, image): &Entry) -> BTreeSet<&'static str> {
    Emit::ALL
        .iter()
        .filter(|e| dir.join(e.file_name(image)).is_file())
        .map(|e| e.name())
        .collect()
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

/// Why a cargo build holds no levels: an image `nros::main!` builds has none,
/// because a proc macro has no build directory to write them to.
const CARGO_ROAD: &str = "built by cargo, whose `nros::main!` road writes no levels yet";

/// Where one in-lane row's build is.
enum Located {
    /// A CMake or Zephyr build, whose configure recorded its entries.
    Recorded {
        label: String,
        build: PathBuf,
    },
    /// A cargo build: no record, and no levels to find.
    Cargo(String),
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
        return Located::Recorded { label, build };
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
    // A cmake row's artifact root is its configure's binary dir, where the
    // record is. A cargo row states a `target_dir`, which may nest
    // (`target-fixtures/<variant>`), or defaults to `<dir>/target`.
    let artifact = Path::new(&row.artifact_root);
    let cargo = !s("target_dir").is_empty() || artifact.file_name().is_some_and(|n| n == "target");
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
    if cargo {
        Located::Cargo(format!("{label}: {CARGO_ROAD}"))
    } else {
        Located::Recorded {
            label,
            build: built_at,
        }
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
    let mut without_levels = Vec::new();
    // Rows that share a build read its record once.
    let mut builds: BTreeMap<PathBuf, Vec<String>> = BTreeMap::new();
    for fixture in fixture_rows() {
        match locate(&fixture) {
            Located::Recorded { label, build } => builds.entry(build).or_default().push(label),
            Located::Cargo(why) => without_levels.push(why),
            Located::OutOfLane(why) => skipped.push(why),
            Located::Unmet(why) => unmet.push(why),
        }
    }
    let mut fail = Vec::new();
    // An image recorded by two rows' builds is one image.
    let mut found: BTreeMap<Entry, BTreeSet<&'static str>> = BTreeMap::new();
    for (build, labels) in &builds {
        let entries = match read_record(build) {
            Ok(entries) => entries,
            Err(e) => {
                fail.push(format!("{}: {e}", labels.join(", ")));
                continue;
            }
        };
        if entries.is_empty() {
            without_levels.push(format!(
                "{}: its configure declared no entry ({})",
                labels.join(", "),
                build.display()
            ));
        }
        for entry in entries {
            let levels = levels_of(&entry);
            if levels.is_empty() {
                without_levels.push(format!(
                    "{} [{}]: {NO_CONTRACTS} ({})",
                    labels.join(", "),
                    entry.1,
                    entry.0.display()
                ));
            } else {
                found.insert(entry, levels);
            }
        }
    }
    let Some(cli) = nros_tests::nros_cli_bin_path() else {
        nros_tests::unmet!("the nros CLI is not built (`just setup-cli`, `source ./activate.sh`)");
    };
    if !without_levels.is_empty() {
        eprintln!(
            "rt-views: {} built entry/row(s) wrote no real-time levels:\n  {}",
            without_levels.len(),
            without_levels.join("\n  ")
        );
    }
    // The images render in parallel, each timed on its own, so the run's time
    // follows the work and a slow image is named rather than timing out the
    // whole test.
    let images: Vec<(&Entry, &BTreeSet<&'static str>)> = found.iter().collect();
    let parallelism = std::thread::available_parallelism().map_or(1, |n| n.get());
    let workers = workers(images.len(), parallelism);
    let budget = budget(images.len(), workers);
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Vec<String>, Duration)>> = Mutex::new(Vec::new());
    let started = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::SeqCst);
                    let Some(((rt_dir, image), levels)) = images.get(i) else {
                        break;
                    };
                    let t = Instant::now();
                    let problems = render_all(&cli, rt_dir, image, levels);
                    let took = t.elapsed();
                    results.lock().unwrap().push((i, problems, took));
                }
            });
        }
    });
    let took = started.elapsed();
    let mut results = results.into_inner().unwrap();
    results.sort_by_key(|(i, ..)| *i);
    // Every image found was rendered: a worker that stopped early would leave
    // an image unchecked and the test green.
    assert_eq!(
        results.len(),
        images.len(),
        "{} image(s) wrote levels but only {} were rendered",
        images.len(),
        results.len()
    );
    let mut rendered = 0;
    for (i, mut problems, image_took) in results {
        let ((rt_dir, image), _) = images[i];
        problems.extend(slow(image, image_took));
        if problems.is_empty() {
            rendered += 1;
            eprintln!(
                "  ok  {image} ({:.1} s, {})",
                image_took.as_secs_f64(),
                rt_dir.display()
            );
        } else {
            fail.push(format!(
                "{image} ({}):\n      {}",
                rt_dir.display(),
                problems.join("\n      ")
            ));
        }
    }
    eprintln!(
        "rt-views: {rendered} image(s) rendered, {} failed, {} without levels, {} out of lane; \
         {:.1} s with {workers} at once, budget {} s",
        fail.len(),
        without_levels.len(),
        skipped.len(),
        took.as_secs_f64(),
        budget.as_secs()
    );
    if took > budget {
        fail.push(format!(
            "rendering {} image(s), {workers} at once, took {:.1} s, over the {} s budget \
             ({} s an image per round)",
            images.len(),
            took.as_secs_f64(),
            budget.as_secs(),
            PER_IMAGE.as_secs()
        ));
    }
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
    if builds.is_empty() && without_levels.is_empty() {
        nros_tests::lane_skip!("every fixture row is outside this run's lane");
    }
    assert!(
        !found.is_empty(),
        "no built image in this lane wrote real-time levels, so no view was checked; \
         {} recorded build(s) were read",
        builds.len()
    );
}

#[test]
fn the_render_budget_grows_with_the_images_and_names_a_slow_one() {
    // Workers never exceed the images or the cap, and never fall to zero.
    assert_eq!(workers(3, 48), 3);
    assert_eq!(workers(40, 48), MAX_WORKERS);
    assert_eq!(workers(40, 2), 2);
    assert_eq!(workers(0, 0), 1);
    // One round per `workers` images, and never less than one.
    assert_eq!(budget(0, 1), PER_IMAGE);
    assert_eq!(budget(1, 1), PER_IMAGE);
    assert_eq!(budget(8, 8), PER_IMAGE);
    assert_eq!(budget(9, 8), PER_IMAGE * 2);
    assert_eq!(budget(40, 8), PER_IMAGE * 5);
    assert!(budget(80, 8) > budget(40, 8), "more images, more budget");
    // A slow image is named with its time; one within the bound is not.
    assert!(slow("img", PER_IMAGE).is_none());
    let msg = slow("img", PER_IMAGE + Duration::from_secs(1)).expect("over the bound");
    assert!(msg.starts_with("img:"), "{msg}");
}

#[test]
fn the_record_names_where_levels_are_and_its_absence_is_an_error() {
    let tmp = tempfile::tempdir().expect("a temporary directory");
    let build = tmp.path().join("build");
    let err = read_record(&build).expect_err("no record is an error, never an empty list");
    assert!(err.contains("rt-record.txt"), "{err}");

    let rt = build.join("sub/nros/rt");
    std::fs::create_dir_all(&rt).unwrap();
    std::fs::write(rt.join(Emit::Tir.file_name("img")), "{}").unwrap();
    std::fs::write(rt.join(Emit::Dir.file_name("img")), "{}").unwrap();
    // Not this entry's: another image, and a non-level file.
    std::fs::write(rt.join(Emit::Rir.file_name("other")), "{}").unwrap();
    std::fs::write(rt.join("nros_priority_plan.json"), "{}").unwrap();
    std::fs::create_dir_all(build.join("nros")).unwrap();
    std::fs::write(
        build.join(RECORD),
        format!("# header\n{}\timg\n{}\tquiet\n", rt.display(), rt.display()),
    )
    .unwrap();
    let entries = read_record(&build).unwrap();
    assert_eq!(entries.len(), 2, "{entries:?}");
    assert_eq!(
        levels_of(&entries[0]).into_iter().collect::<Vec<_>>(),
        ["dir", "tir"]
    );
    assert!(levels_of(&entries[1]).is_empty());

    std::fs::write(build.join(RECORD), "# header\n").unwrap();
    assert!(read_record(&build).unwrap().is_empty());
    std::fs::write(build.join(RECORD), "no tab here\n").unwrap();
    assert!(read_record(&build).is_err());
}
