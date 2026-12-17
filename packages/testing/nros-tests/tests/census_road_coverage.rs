//! Issue 3150 (GL-0160) -- on every build road, in every language it builds, a
//! built image's sizing descriptor states the counts the image declares, or
//! refuses them naming an issue.
//!
//! Each road that counted an image for itself drifted, and each time the build
//! succeeded: a model road stated one node for an image that registers three
//! (issue 1407), a standalone leaf failed on a budget it never received (issue
//! 1378), and one road stopped handing the descriptor to the census host build
//! (PR #5569). This test reads, for every row `config/census-road-coverage.toml`
//! names, the descriptor the row's BUILD left, and asks three things:
//!
//! * the descriptor exists, and `nros-sizing-descriptor` (the one reader) reads it;
//! * each entity count of `[image]` ([`COUNTS`]) is STATED or REFUSED with a
//!   reason naming an issue -- never absent, which is "nobody said";
//! * a stated count equals the image's OWN declaration: for a host image, every
//!   count from the census its built program writes when run with
//!   `$NROS_CENSUS_OUT` (no router, no build); for a standalone leaf, the census
//!   its configure read; for a cross image, which cannot run here, its node
//!   count from its plan (`nros image show --nodes`). No number in this file is
//!   a count.
//!
//! Which rows, and that they are total over the roads and languages, is the
//! static half (`just check census-road-coverage`). This half builds nothing
//! (AGENTS.md "No compilation inside tests"). A row outside the run's lane is
//! skipped; an in-lane row whose build is absent is an UNMET precondition, and
//! a stale one, or one whose road wrote no descriptor, fails.
//!
//! Run with: `cargo nextest run -p nros-tests --test census_road_coverage`

use std::{
    path::{Path, PathBuf},
    process::Command,
};

use nros_sizing_descriptor::{Fact, SizingDescriptor};
use nros_tests::{fixtures, project_root};

const TABLE: &str = "config/census-road-coverage.toml";

/// The `[image]` entity counts an image declares, each with the key of the
/// census node array that counts the same kind (`None`: the census has no
/// array for it, so only stated-or-refused is asked). `node_count` is counted
/// over the census's `nodes` itself.
const COUNTS: &[(&str, Option<&str>)] = &[
    ("node_count", None),
    ("subscription_entities", Some("subscribers")),
    ("timer_entities", Some("timers")),
    ("service_server_entities", Some("services")),
    ("service_client_entities", Some("service_clients")),
    ("action_server_entities", Some("actions")),
    ("action_client_entities", Some("action_clients")),
    ("guard_condition_entities", Some("guard_conditions")),
];

fn count(desc: &SizingDescriptor, field: &str) -> Fact<usize> {
    let i = &desc.image;
    match field {
        "node_count" => i.node_count(),
        "subscription_entities" => i.subscription_entities(),
        "timer_entities" => i.timer_entities(),
        "service_server_entities" => i.service_server_entities(),
        "service_client_entities" => i.service_client_entities(),
        "action_server_entities" => i.action_server_entities(),
        "action_client_entities" => i.action_client_entities(),
        "guard_condition_entities" => i.guard_condition_entities(),
        other => unreachable!("COUNTS names `{other}`, which `count` does not read"),
    }
}

/// One `[[image]]` of the coverage table.
struct Entry {
    road: String,
    lang: String,
    row: String,
}

fn entries() -> Vec<Entry> {
    let path = project_root().join(TABLE);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let doc: toml::Value =
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let field = |t: &toml::Value, k: &str| {
        t.get(k)
            .and_then(toml::Value::as_str)
            .unwrap_or_else(|| panic!("{TABLE}: an [[image]] has no `{k}`"))
            .to_string()
    };
    doc.get("image")
        .and_then(toml::Value::as_array)
        .unwrap_or_else(|| panic!("{TABLE} lists no [[image]]"))
        .iter()
        .map(|t| Entry {
            road: field(t, "road"),
            lang: field(t, "lang"),
            row: field(t, "row"),
        })
        .collect()
}

/// Does a refusal reason name an issue (`issue 1393`, `issues 1655`, `#1393`,
/// or a link to `docs/issues/NNNN-...`)?
fn names_an_issue(reason: &str) -> bool {
    let lower = reason.to_ascii_lowercase();
    let digits_after = |s: &str| {
        let s = s.trim_start_matches([' ', '#', '-']);
        s.chars().take_while(char::is_ascii_digit).count() >= 3
    };
    lower
        .match_indices("issue")
        .any(|(i, w)| digits_after(lower[i + w.len()..].trim_start_matches('s')))
        || lower.match_indices("issues/").any(|(i, w)| {
            let rest = &lower[i + w.len()..];
            digits_after(rest.strip_prefix("archived/").unwrap_or(rest))
        })
}

/// What a row's image declares, read from its own plan or census.
#[derive(Default)]
struct Declared {
    /// Where the numbers come from, for messages.
    source: String,
    nodes: Option<usize>,
    /// Per census array key, when a census was read.
    census: Option<serde_json::Value>,
}

impl Declared {
    fn of(&self, field: &str, key: Option<&str>) -> Option<usize> {
        if field == "node_count" {
            return self.nodes;
        }
        let nodes = self.census.as_ref()?.get("nodes")?.as_array()?;
        let key = key?;
        // A census that records no array of this kind says nothing about it.
        if !nodes.iter().any(|n| n.get(key).is_some()) {
            return None;
        }
        Some(
            nodes
                .iter()
                .filter_map(|n| n.get(key).and_then(serde_json::Value::as_array))
                .flatten()
                .filter(|entity| !is_infra(entity))
                .count(),
        )
    }
}

/// An entity the ENTRY registers on every node's behalf (the parameter and
/// lifecycle service families), which no component declares: the descriptor
/// counts these apart (`service_server_queryables`, `param_service_nodes`), so
/// a census row of one is not a declared entity. The rule is the census
/// reader's own (`is_infra_interface` in `nros-cli-core/src/entity_census.rs`):
/// by INTERFACE package, never by endpoint name.
fn is_infra(entity: &serde_json::Value) -> bool {
    let package = entity
        .get("interface")
        .and_then(|i| i.get("package"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    package == "rcl_interfaces" || package == "lifecycle_msgs"
}

/// The checks for one built descriptor; each finding names the field.
fn check_descriptor(desc: &SizingDescriptor, declared: &Declared) -> Vec<String> {
    let mut out = Vec::new();
    for (field, key) in COUNTS {
        // What was compared, per count, so a green run shows it was not vacuous.
        let want = declared.of(field, *key);
        let shown = |d: Option<usize>| d.map_or("-".to_string(), |n| n.to_string());
        match count(desc, field) {
            Fact::Stated(v) => eprintln!("      {field}: stated {v}, declared {}", shown(want)),
            Fact::Refused(ref r) => {
                eprintln!("      {field}: refused ({r}), declared {}", shown(want))
            }
            Fact::Absent => eprintln!("      {field}: absent, declared {}", shown(want)),
        }
        match count(desc, field) {
            Fact::Stated(v) => {
                if let Some(want) = declared.of(field, *key)
                    && v != want
                {
                    out.push(format!(
                        "`{field}` is stated as {v}, and the image declares {want} ({})",
                        declared.source
                    ));
                }
            }
            Fact::Refused(reason) if !names_an_issue(&reason) => out.push(format!(
                "`{field}` is refused with a reason that names no issue: {reason}"
            )),
            Fact::Refused(_) => {}
            Fact::Absent => out.push(format!(
                "`{field}` is absent: the road neither stated it nor refused it"
            )),
        }
    }
    out
}

/// `nros <args>`, its stdout, or the failure text.
fn nros(cli: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new(cli)
        .args(args)
        .output()
        .map_err(|e| format!("spawn `nros {}`: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "`nros {}` exited {}: {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// A row's verdict.
enum Verdict {
    Pass,
    OutOfLane(String),
    Unmet(String),
    Fail(String),
}

/// A row with a bringup: `nros image show` names the descriptor its configure
/// wrote and the nodes its plan starts. `west_build` is the build dir of a row
/// the west lane builds, which holds that row's own descriptor.
fn check_bringup_row(
    cli: &Path,
    e: &Entry,
    row: &toml::Value,
    dir: &Path,
    west_build: Option<&Path>,
) -> Verdict {
    let s = |k: &str| row.get(k).and_then(toml::Value::as_str).unwrap_or("");
    let bringup = Path::new(s("bringup"))
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let image = format!("{bringup}:{}", s("image"));
    let ws = dir.to_string_lossy();
    // #6577 -- a WEST row is built with `-d <zephyr_build_root>/<west_build_name>`,
    // so its descriptor is read from that build dir. `nros image show --derived`
    // names the descriptor of `nros build`'s own build dir under the leaf, which
    // the west lane never writes, so asking it read every built west row as "no
    // derived configuration yet".
    //
    // GitHub #7033 -- and it is the descriptor the west configure NAMED TO
    // CARGO, never `<image>_entry.toml`. Only a C/C++ application has an entry
    // writing that file into the west build; a Rust one calls no
    // `nano_ros_entry()`, and `nros build`'s resolve phase composes its
    // descriptor in the resolve dir. Both roads copy the one they pick to the
    // same place and record it in the same fragment, so one rule reads both.
    let descriptor = match west_build {
        Some(build) => match west_named_descriptor(build) {
            Ok(p) => p,
            Err(v) => return v,
        },
        None => match derived_descriptor(cli, &image, &ws) {
            Ok(p) => p,
            Err(v) => return v,
        },
    };
    let declared = if s("platform") == "linux" {
        match host_census(e, s("image")) {
            Ok(d) => d,
            Err(v) => return v,
        }
    } else {
        // A cross image cannot run here: its plan names the nodes it starts.
        match nros(
            cli,
            &[
                "image",
                "show",
                &image,
                "--workspace",
                &ws,
                "--nodes",
                "--json",
            ],
        )
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|e| e.to_string()))
        {
            Ok(v) => Declared {
                source: format!("the plan of `{image}`"),
                nodes: v["item"]["planned_nodes"].as_array().map(Vec::len),
                census: None,
            },
            Err(e) => return Verdict::Fail(e),
        }
    };
    read_and_check(&descriptor, &declared)
}

/// The descriptor a west configure named to cargo, as its own fragment
/// (`nros_sizing_descriptor_west_fragment`, `<build>/nros/sizing/
/// west-cargo-descriptor.cmake`) records it: `set(NROS_SIZING_DESCRIPTOR_FOR_CARGO
/// "<path>")`, the path empty when the configure named none. The C/C++ entry
/// and the Rust resolve phase both write it, so it is the one answer for every
/// west language (GitHub #7033).
fn west_named_descriptor(build: &Path) -> Result<PathBuf, Verdict> {
    let fragment = build.join("nros/sizing/west-cargo-descriptor.cmake");
    let text = std::fs::read_to_string(&fragment).map_err(|e| {
        Verdict::Fail(format!(
            "no sizing-descriptor decision at {}: the west configure recorded none ({e})",
            fragment.display()
        ))
    })?;
    let named = text
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("set(NROS_SIZING_DESCRIPTOR_FOR_CARGO ")
        })
        .filter_map(|rest| rest.strip_suffix(')'))
        .map(|v| v.trim().trim_matches('"'))
        .next_back()
        .ok_or_else(|| {
            Verdict::Fail(format!(
                "{}: no `NROS_SIZING_DESCRIPTOR_FOR_CARGO` line",
                fragment.display()
            ))
        })?;
    if named.is_empty() {
        return Err(Verdict::Fail(format!(
            "{}: the west configure named no sizing descriptor to cargo",
            fragment.display()
        )));
    }
    Ok(PathBuf::from(named))
}

/// The descriptor `nros image show --derived` names for `image`: the one its
/// `nros build` road wrote.
fn derived_descriptor(cli: &Path, image: &str, ws: &str) -> Result<PathBuf, Verdict> {
    let shown = nros(
        cli,
        &[
            "image",
            "show",
            image,
            "--workspace",
            ws,
            "--derived",
            "--json",
        ],
    )
    .map_err(Verdict::Fail)?;
    let doc: serde_json::Value = serde_json::from_str(&shown)
        .map_err(|e| Verdict::Fail(format!("`nros image show --json` is not JSON: {e}")))?;
    doc["item"]["derived"]["descriptor"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| {
            Verdict::Fail(format!(
                "`nros image show {image}` names no descriptor: {doc}"
            ))
        })
}

/// A HOST image's declared counts: the census its own built program writes
/// (`$NROS_CENSUS_OUT`, `nros_tests::census`), which is what the code creates.
/// Its generated entry is `<image>_entry`, resolved through the row like every
/// other workspace resolver; running it builds nothing.
fn host_census(e: &Entry, image: &str) -> Result<Declared, Verdict> {
    let program = format!("{image}_entry");
    let resolved = if e.road == "Cargo" {
        fixtures::build_workspace_rust_generated_entry(&e.row, &program)
    } else {
        fixtures::build_workspace_cmake_generated_entry(&e.row, &program)
    };
    let bin = resolved.map_err(|err| Verdict::Fail(format!("{}: {err}", e.row)))?;
    let taken = nros_tests::census::take(&bin, std::time::Duration::from_secs(20));
    if !taken.status.success() {
        return Err(Verdict::Fail(format!(
            "the census run of {} exited {}: {}",
            bin.display(),
            taken.status,
            taken.raw
        )));
    }
    Ok(Declared {
        source: format!("the census of {}", bin.display()),
        nodes: taken.json["nodes"].as_array().map(Vec::len),
        census: Some(taken.json),
    })
}

/// A standalone leaf (no bringup): its descriptor is the one file its configure
/// wrote under the build dir, and its counts are the census that configure read.
fn check_leaf_row(cli: &Path, dir: &Path, build: &Path) -> Verdict {
    let sizing = build.join(nros_sizing_descriptor::SIZING_SUBDIR);
    let files: Vec<PathBuf> = std::fs::read_dir(&sizing)
        .map(|it| {
            it.filter_map(Result::ok)
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "toml"))
                .collect()
        })
        .unwrap_or_default();
    let [path] = files.as_slice() else {
        return Verdict::Fail(format!(
            "the leaf's build wrote {} sizing descriptor(s) under {}; a standalone leaf \
             configures one entry, so one is expected",
            files.len(),
            sizing.display()
        ));
    };
    let census_path = match nros(
        cli,
        &[
            "dev",
            "image",
            "entity-census",
            "path",
            "--leaf",
            &dir.to_string_lossy(),
        ],
    ) {
        Ok(p) => PathBuf::from(p.trim()),
        Err(e) => return Verdict::Fail(e),
    };
    let census = match std::fs::read_to_string(&census_path)
        .map_err(|e| e.to_string())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|e| e.to_string()))
    {
        Ok(v) => v,
        Err(e) => {
            return Verdict::Fail(format!(
                "the leaf's census {} is unreadable ({e}); its configure sized from it",
                census_path.display()
            ));
        }
    };
    // `take` wraps the recorder's document with its provenance.
    let census = census.get("census").cloned().unwrap_or(census);
    let declared = Declared {
        source: format!("the census at {}", census_path.display()),
        nodes: census["nodes"].as_array().map(Vec::len),
        census: Some(census),
    };
    read_and_check(path, &declared)
}

fn read_and_check(path: &Path, declared: &Declared) -> Verdict {
    if !path.is_file() {
        return Verdict::Fail(format!(
            "no sizing descriptor at {}: the road did not write one",
            path.display()
        ));
    }
    eprintln!("    {} ({})", path.display(), declared.source);
    let desc = match nros_sizing_descriptor::read(path) {
        Ok(d) => d,
        Err(e) => return Verdict::Fail(format!("{}: {e}", path.display())),
    };
    match check_descriptor(&desc, declared).as_slice() {
        [] => Verdict::Pass,
        found => Verdict::Fail(format!(
            "{}:\n      {}",
            path.display(),
            found.join("\n      ")
        )),
    }
}

fn check_row(cli: Option<&Path>, e: &Entry, fixture: &toml::Value) -> Verdict {
    // A west row is scoped by its build dir, the way every west resolver is:
    // `manifest_rows()` drops west rows, so the check below would find none and
    // fail closed, and a leaf the lane never built read as UNMET (#6225).
    if let Some(build_name) = fixture.get("west_build_name").and_then(toml::Value::as_str)
        && let Some(why) = fixtures::lane::west_leaf_out_of_lane(build_name, &e.row)
    {
        return Verdict::OutOfLane(why.lines().next().unwrap_or(&why).to_string());
    }
    let lane_row = fixtures::lane::manifest_rows()
        .iter()
        .find(|r| r.id == e.row);
    // A row the manifest cannot attribute fails closed: it runs.
    if let (Some(coords), Some(row)) = (fixtures::lane::run_coords(), lane_row)
        && !fixtures::lane::is_in_lane(row, coords)
    {
        return Verdict::OutOfLane(format!("{} ({})", e.row, row.coord_str()));
    }
    let Some(cli) = cli else {
        return Verdict::Unmet(format!(
            "{}: the nros CLI is not built (`just setup-cli`, `source ./activate.sh`)",
            e.row
        ));
    };
    let dir = project_root().join(
        fixture
            .get("dir")
            .and_then(toml::Value::as_str)
            .unwrap_or(""),
    );
    // A WEST row is built by the west lane, which never writes the cargo/cmake
    // workspace stamp (`skip_probe` in fixtures.toml says so), so asking
    // `workspace_row_build_is_current` read every west row as "not built here",
    // built or not. Run 48727694239 (tier 2, 2026-12-11) was red on exactly that
    // (#6225's follow-up). Ask the west build itself, and when it is absent ask
    // the recorded fixture build whether this lane left it out: a leaf the
    // lane's build deliberately omitted is out of lane, never UNMET (0828).
    if let Some(build_name) = fixture.get("west_build_name").and_then(toml::Value::as_str) {
        let build = nros_tests::zephyr::zephyr_build_root().join(build_name);
        let zephyr = build.join("zephyr");
        let exe = zephyr.join("zephyr.exe");
        if !exe.is_file() && !zephyr.join("zephyr.elf").is_file() {
            if let Some(why) = fixtures::lane::recorded_build_omits(&exe) {
                return Verdict::OutOfLane(format!(
                    "{}: {}",
                    e.row,
                    why.lines().next().unwrap_or(&why)
                ));
            }
            return Verdict::Unmet(format!(
                "{}: west leaf {build_name} is not built here ({} is absent; \
                 `just build-test-fixtures` for its lane)",
                e.row,
                zephyr.display()
            ));
        }
        return check_bringup_row(cli, e, fixture, &dir, Some(&build));
    }
    let has_bringup = fixture.get("bringup").is_some();
    if has_bringup {
        match fixtures::workspace_row_build_is_current(&e.row) {
            Ok(true) => {}
            Ok(false) => {
                return Verdict::Unmet(format!(
                    "{}: not built here (`just build-test-fixtures` for its lane)",
                    e.row
                ));
            }
            Err(err) => return Verdict::Fail(format!("{}: {err}", e.row)),
        }
        return check_bringup_row(cli, e, fixture, &dir, None);
    }
    let Some(root) = lane_row
        .map(|r| r.artifact_root.as_str())
        .filter(|r| !r.is_empty())
    else {
        return Verdict::Fail(format!(
            "{}: the manifest names no build dir for this row (`fixtures-manifest.py coords`)",
            e.row
        ));
    };
    let build = project_root().join(root);
    if !build.is_dir() {
        return Verdict::Unmet(format!(
            "{}: not built here ({} is absent; `just build-test-fixtures` for its lane)",
            e.row,
            build.display()
        ));
    }
    check_leaf_row(cli, &dir, &build)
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
fn every_road_states_the_counts_its_images_declare() {
    let rows = fixture_rows();
    let mut fail = Vec::new();
    let mut unmet = Vec::new();
    let mut skipped = Vec::new();
    let mut passed = 0;
    let cli = nros_tests::nros_cli_bin_path();
    for e in entries() {
        let Some(fixture) = rows
            .iter()
            .find(|r| r.get("id").and_then(toml::Value::as_str) == Some(e.row.as_str()))
        else {
            fail.push(format!(
                "{}/{}: no row `{}` in examples/fixtures.toml (`just check census-road-coverage`)",
                e.road, e.lang, e.row
            ));
            continue;
        };
        eprintln!("  {}/{} via {}:", e.road, e.lang, e.row);
        let verdict = check_row(cli.as_deref(), &e, fixture);
        let pair = format!("{}/{} via {}", e.road, e.lang, e.row);
        match verdict {
            Verdict::Pass => passed += 1,
            Verdict::OutOfLane(why) => skipped.push(why),
            Verdict::Unmet(why) => unmet.push(format!("{pair}: {why}")),
            Verdict::Fail(why) => fail.push(format!("{pair}: {why}")),
        }
    }
    eprintln!(
        "census-road-coverage: {passed} checked, {} out of lane, {} unmet, {} failed",
        skipped.len(),
        unmet.len(),
        fail.len()
    );
    if !fail.is_empty() {
        let mut msg = fail.join("\n  ");
        if !unmet.is_empty() {
            msg.push_str(&format!("\n  (also unmet: {})", unmet.join("; ")));
        }
        panic!("a road's descriptor does not state what its image declares:\n  {msg}");
    }
    if !unmet.is_empty() {
        nros_tests::unmet!("{}", unmet.join("\n  "));
    }
    if passed == 0 {
        nros_tests::lane_skip!(
            "every row of {TABLE} is outside this run's lane: {}",
            skipped.join(", ")
        );
    }
}

#[test]
fn a_refusal_reason_names_an_issue_by_any_of_its_spellings() {
    for named in [
        "needs the bound inventory ([issue 1393](../issues/archived/1393-x.md))",
        "see issues 1655",
        concat!("issue #", "1522: no probe observed it"),
        "docs/issues/archived/1594-model-road.md",
    ] {
        assert!(names_an_issue(named), "{named}");
    }
    for unnamed in [
        "the producer could not count it",
        "an issue with the input",
        "issue 12",
    ] {
        assert!(!names_an_issue(unnamed), "{unnamed}");
    }
}
