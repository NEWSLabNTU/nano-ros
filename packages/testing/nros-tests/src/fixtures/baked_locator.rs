//! Issue 1581 — the locator a workspace fixture row's image BAKES, read from the
//! same inputs its build reads.
//!
//! A test that runs a baked image starts its router on `alloc::port_of(...)`;
//! the image dials whatever its build compiled in. Those are two sources, and
//! when they part the image fails `Executor::open: ConnectionFailed` before any
//! code under test runs — which reads as a network or timing fault, not as the
//! configuration fault it is. Issue 1581 was four images that lost their
//! locator in a migration and fell back to the board default for a month.
//!
//! [`assert_row_dials_port`] closes the pair: a resolver that knows its cell
//! checks the row's baked locator against the allocator's port and panics with
//! both named. The carriers, in the order the build applies them:
//!
//! 1. the bringup's `system.toml` — `[image.<id>] locator` over
//!    `[image_defaults]` over `[system]` (`nros_orchestration_ir::leaf_system`);
//! 2. the row's `env.NROS_ENTRY_LOCATOR` (boards that `option_env!` it; the
//!    build reads no `NROS_LOCATOR` since phase-581 W6);
//! 3. the row's `cmake_defs.NROS_ENTRY_LOCATOR` (cmake lanes);
//! 4. the row's `west_zenoh_locator` (Zephyr west lanes).
//!
//! Which carrier a BOARD actually reads is `check-image-locator-bake`'s
//! question; this module answers "which port did the row ask for". The two
//! are sound only together: carrier 2 is honoured here as the build would, and
//! the gate is what refuses it on a board that never reads it — exactly the
//! threadx-linux row 1581 found, whose `NROS_LOCATOR` named the right port and
//! reached nothing.

use std::path::Path;

/// Parse a whole TOML DOCUMENT. `str::parse::<toml::Value>` reads a single
/// value, not a document, and rejects `[[table]]` at column 1.
fn read_doc(path: &Path) -> Result<toml::Value, String> {
    let text =
        std::fs::read_to_string(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    toml::from_str::<toml::Table>(&text)
        .map(toml::Value::Table)
        .map_err(|e| format!("parse {}: {e}", path.display()))
}

fn str_at<'a>(t: &'a toml::Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().try_fold(t, |v, k| v.get(k))?.as_str()
}

/// The row with this `id` in `<root>/examples/fixtures.toml`, as the manifest
/// reader RESOLVES it (`fixtures-manifest.py row`): authored rows, the rows
/// derived from the board packages, and derived fields. Parsing the file here
/// saw none of the derived ones, so a board example's row did not exist for
/// this module (re-cut 6, `a_rows_entry_registers_its_nodes_at_runtime`).
/// `Ok(None)` when no row has the id.
pub fn resolved_row(root: &Path, fixture_id: &str) -> Result<Option<toml::Value>, String> {
    // Looked up in the shared copy: cloning every row to find one cost a
    // measured 1.5 s -> 9 s on a test that asks once per row (debug build).
    Ok(cached_rows(root)?
        .iter()
        .find(|r| r.get("id").and_then(|v| v.as_str()) == Some(fixture_id))
        .cloned())
}

/// Every row of `<root>/examples/fixtures.toml`, of every kind, as
/// [`resolved_row`] reads them (derived rows and fields included). Read once
/// per process and root, as `workspace_fixture_records` reads its records
/// (issue 1984).
pub fn resolved_rows(root: &Path) -> Result<Vec<toml::Value>, String> {
    Ok(cached_rows(root)?.as_ref().clone())
}

fn cached_rows(root: &Path) -> Result<std::sync::Arc<Vec<toml::Value>>, String> {
    type Rows = std::sync::Arc<Vec<toml::Value>>;
    static CACHE: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, Rows>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(rows) = cache.get(root) {
        return Ok(rows.clone());
    }
    let manifest = root.join("examples/fixtures.toml");
    let script = crate::project_root().join("scripts/build/fixtures-manifest.py");
    let out = crate::run_shared::output(
        std::process::Command::new("python3")
            .arg(&script)
            .arg("--manifest")
            .arg(&manifest)
            .arg("row")
            .current_dir(crate::project_root()),
    )
    .map_err(|e| format!("run {}: {e}", script.display()))?;
    if !out.status.success() {
        return Err(format!(
            "{} row: {}",
            script.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    let mut rows = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        if line.trim().is_empty() {
            continue;
        }
        let doc: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("parse `{line}`: {e}"))?;
        rows.push(toml::Value::try_from(&doc["row"]).map_err(|e| format!("parse `{line}`: {e}"))?);
    }
    let rows = std::sync::Arc::new(rows);
    cache.insert(root.to_path_buf(), rows.clone());
    Ok(rows)
}

/// A string field of `fixture_id`'s manifest row (`target`, …), or `None`
/// when the row or the field is absent.
pub fn row_str(fixture_id: &str, key: &str) -> Option<String> {
    let row = resolved_row(&crate::project_root(), fixture_id).ok()??;
    str_at(&row, &[key]).map(str::to_owned)
}

/// `[image.<id>] locator` over `[image_defaults]`, then `[system]` —
/// `nros_orchestration_ir::leaf_system`'s precedence, the same reading
/// `scripts/lib/image_locator.py` gives. (RFC-0109 D6 retired the network
/// `router` that once ranked between them.)
fn stated_locator(doc: &toml::Value, id: &str) -> Option<String> {
    str_at(doc, &["image", id, "locator"])
        .or_else(|| str_at(doc, &["image_defaults", "locator"]))
        .or_else(|| str_at(doc, &["system", "locator"]))
        .map(str::to_owned)
}

/// The locator `fixture_id`'s image bakes, resolved against the checkout at
/// `root`. `Err` names what was missing.
pub fn baked_locator_in(root: &Path, fixture_id: &str) -> Result<String, String> {
    let manifest_path = root.join("examples/fixtures.toml");
    let row = resolved_row(root, fixture_id)?
        .ok_or_else(|| format!("no row `{fixture_id}` in {}", manifest_path.display()))?;

    if let (Some(dir), Some(image)) = (str_at(&row, &["dir"]), str_at(&row, &["image"])) {
        let bringup = str_at(&row, &["bringup"]).unwrap_or("src/demo_bringup");
        let path = root.join(dir).join(bringup).join("system.toml");
        let doc = read_doc(&path)?;
        let id = image.rsplit(':').next().unwrap_or(image);
        if let Some(l) = stated_locator(&doc, id) {
            return Ok(l);
        }
    } else if let (Some(dir), None) = (str_at(&row, &["dir"]), str_at(&row, &["image"])) {
        // Issue 1865 — a single-package LEAF row (phase-484 W4e): no `image`,
        // its own `system.toml` beside its `Cargo.toml` declaring ONE image,
        // which `nros::main!` bakes exactly as a bringup's. The same reading
        // `scripts/lib/image_locator.py` gives the router recipes.
        let leaf = root.join(dir);
        if leaf.join("Cargo.toml").is_file() && leaf.join("system.toml").is_file() {
            let path = leaf.join("system.toml");
            let doc = read_doc(&path)?;
            let images: Vec<&String> = doc
                .get("image")
                .and_then(|v| v.as_table())
                .map(|t| t.keys().collect())
                .unwrap_or_default();
            // The leaf reader's rule: its one image, else the one
            // `[system] default_images` names.
            let default = doc
                .get("system")
                .and_then(|s| s.get("default_images"))
                .and_then(|d| d.as_array())
                .and_then(|d| match d.as_slice() {
                    [one] => one.as_str(),
                    _ => None,
                })
                .and_then(|one| images.iter().copied().find(|i| i.as_str() == one));
            let chosen = match images.as_slice() {
                [id] => Some(*id),
                _ => default,
            };
            if let Some(id) = chosen {
                if let Some(l) = stated_locator(&doc, id) {
                    return Ok(l);
                }
            }
        }
    }
    str_at(&row, &["env", "NROS_ENTRY_LOCATOR"])
        .or_else(|| str_at(&row, &["cmake_defs", "NROS_ENTRY_LOCATOR"]))
        .or_else(|| str_at(&row, &["west_zenoh_locator"]))
        .map(str::to_owned)
        .ok_or_else(|| {
            format!(
                "fixture row `{fixture_id}` bakes NO locator — neither its image's system.toml \
                 nor the row states one, so the image dials its board's compiled-in default \
                 (issue 1581)"
            )
        })
}

/// The TCP port of a `tcp/<host>:<port>` locator.
pub fn locator_port(locator: &str) -> Option<u16> {
    locator.rsplit(':').next()?.parse().ok()
}

/// Panic unless `fixture_id`'s baked locator dials `port` — the router the test
/// is about to start. Called by resolvers that know their matrix cell, so a
/// mismatch is a named configuration failure instead of a `ConnectionFailed`.
pub fn assert_row_dials_port(fixture_id: &str, port: u16) {
    let locator = baked_locator_in(&crate::project_root(), fixture_id)
        .unwrap_or_else(|e| panic!("issue 1581: {e}"));
    assert_eq!(
        locator_port(&locator),
        Some(port),
        "issue 1581: fixture row `{fixture_id}` bakes `{locator}`, but its cell's router is \
         `alloc::port_of(...)` = {port}. The image would dial a port no test listens on and \
         fail `Executor::open: ConnectionFailed` before any code under test runs. Fix the \
         image's `locator` in its bringup system.toml (or the row's carrier)."
    );
}

/// Issue 2780 -- the XRCE twin of [`assert_row_dials_port`]: a row's
/// `west_xrce_agent_port` must be its cell's `alloc::xrce_agent_port_of(...)`,
/// because the test starts the Agent THERE. The fixture lane checks this only
/// for the role leaves it can map to a cell (`zephyr-fixture-leaves.sh`'s
/// `workload_for_image`), so a workspace image row has no other check. The
/// lifecycle-pair row baked 5680 against an Agent on 5780 (C's language
/// index is 1, not 0): the image booted, sent CREATE_CLIENT to a port nobody
/// listened on, and the cell failed in `Executor::open` with no fault anywhere.
pub fn assert_row_dials_agent_port(fixture_id: &str, port: u16) {
    let row = resolved_row(&crate::project_root(), fixture_id)
        .unwrap_or_else(|e| panic!("issue 2780: {e}"))
        .unwrap_or_else(|| panic!("issue 2780: no fixture row `{fixture_id}`"));
    let baked = row.get("west_xrce_agent_port").and_then(|v| v.as_integer());
    assert_eq!(
        baked,
        Some(i64::from(port)),
        "issue 2780: fixture row `{fixture_id}` bakes west_xrce_agent_port = {baked:?}, but its \
         cell's Agent is `alloc::xrce_agent_port_of(...)` = {port}. The image would send \
         CREATE_CLIENT to a port no Agent listens on and fail `Executor::open` before any \
         code under test runs. Fix the row's `west_xrce_agent_port`."
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        alloc::port_of,
        matrix::{Lang, PlatformId, Workload},
    };

    // GitHub #7437.
    /// The FreeRTOS async service client row bakes its cell's port.
    #[test]
    fn async_service_client_freertos_row_dials_its_port() {
        let root = crate::project_root();
        let id = "async-service-client-freertos";
        let want = port_of(
            PlatformId::FreertosMps2,
            Lang::Rust,
            Workload::AsyncServiceClient,
        );
        let loc = baked_locator_in(&root, id).unwrap_or_else(|e| panic!("{id}: {e}"));
        assert_eq!(locator_port(&loc), Some(want), "{id}: bakes `{loc}`");
    }

    // GitHub #6820.
    /// The pass-tail handoff rows bake their ports: the positive on its
    /// cell's, the negative control on its aux slot.
    #[test]
    fn pass_tail_handoff_rows_dial_their_ports() {
        let root = crate::project_root();
        for (id, want) in [
            (
                "pass-tail-handoff-freertos",
                port_of(
                    PlatformId::FreertosMps2,
                    Lang::Rust,
                    Workload::PassTailHandoff,
                ),
            ),
            (
                "pass-tail-handoff-freertos-whole",
                crate::alloc::PASS_TAIL_HANDOFF_WHOLE_PORT,
            ),
        ] {
            let loc = baked_locator_in(&root, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            assert_eq!(locator_port(&loc), Some(want), "{id}: bakes `{loc}`");
        }
    }

    /// Every embedded RealtimeSchedTasks row bakes its cell's allocator port. Static:
    /// reads the manifest and the bringups, needs no fixture. The rows are named
    /// here because a manifest row carries no workload.
    #[test]
    fn realtime_sched_task_rows_dial_their_allocator_port() {
        use Lang::*;
        use PlatformId::*;
        let rows: &[(&str, PlatformId, Lang)] = &[
            ("workspace-rust-freertos-realtime", FreertosMps2, Rust),
            ("workspace-c-freertos-realtime", FreertosMps2, C),
            ("workspace-cpp-freertos-realtime", FreertosMps2, Cpp),
            ("workspace-rust-threadx-linux-realtime", ThreadxLinux, Rust),
            ("workspace-rust-nuttx-realtime", NuttxArm, Rust),
            ("workspace-c-nuttx-realtime", NuttxArm, C),
            ("workspace-cpp-nuttx-realtime", NuttxArm, Cpp),
            ("workspace-rust-nuttx-riscv-realtime", NuttxRiscv, Rust),
            ("workspace-c-nuttx-riscv-realtime", NuttxRiscv, C),
            ("workspace-cpp-nuttx-riscv-realtime", NuttxRiscv, Cpp),
        ];
        let root = crate::project_root();
        let bad: Vec<String> = rows
            .iter()
            .filter_map(|&(id, p, l)| {
                let want = port_of(p, l, Workload::RealtimeSchedTasks);
                match baked_locator_in(&root, id) {
                    Ok(loc) if locator_port(&loc) == Some(want) => None,
                    Ok(loc) => Some(format!("{id}: bakes `{loc}`, cell wants port {want}")),
                    Err(e) => Some(format!("{id}: {e}")),
                }
            })
            .collect();
        assert!(bad.is_empty(), "issue 1581:\n  {}", bad.join("\n  "));
    }

    /// Issue 2342 (phase-546) — the freertos-posix zenoh row's bringup states
    /// its locator by hand while its test starts the router on `port_of`, so
    /// the two are held equal here, without a fixture build.
    #[test]
    fn freertos_posix_zenoh_row_dials_its_allocator_port() {
        let want = port_of(PlatformId::FreertosPosix, Lang::C, Workload::EntryPubsub);
        let loc = baked_locator_in(&crate::project_root(), "workspace-c-freertos-posix-zenoh")
            .unwrap_or_else(|e| panic!("issue 1581: {e}"));
        assert_eq!(
            locator_port(&loc),
            Some(want),
            "issue 1581: workspace-c-freertos-posix-zenoh bakes `{loc}`, cell wants port {want}"
        );
    }

    /// Issue 1865 — the RTIC run-plan leaf dials its own allocator slot.
    /// `just qemu test-rtic-main-e2e` starts its router on whatever the leaf
    /// states, so the two cannot part; this holds the STATED port to the
    /// allocator's, so the slot cannot drift onto another image's router.
    #[test]
    fn rtic_run_plan_leaf_dials_its_aux_port() {
        let loc = baked_locator_in(&crate::project_root(), "baremetal-rtic-run-plan-e2e")
            .unwrap_or_else(|e| panic!("issue 1865: {e}"));
        assert_eq!(
            locator_port(&loc),
            Some(crate::alloc::BAREMETAL_RTIC_RUN_PLAN_PORT),
            "issue 1865: the RTIC run-plan leaf bakes `{loc}`"
        );
    }

    /// A row DERIVED from a board package (a board example) is a row here too:
    /// this module used to parse fixtures.toml itself and saw only authored
    /// rows, so the threadx-linux board example's talker had "no row".
    #[test]
    fn a_derived_board_example_row_is_found() {
        let id = "board-example-threadx-linux-talker";
        let got = baked_locator_in(&crate::project_root(), id);
        assert!(
            !got.as_ref().is_err_and(|e| e.starts_with("no row")),
            "{id}: {got:?}"
        );
    }

    /// Negative control: a row with no carrier is an error, not a default.
    #[test]
    fn a_row_with_no_carrier_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let bringup = dir.join("ws/src/b");
        std::fs::create_dir_all(&bringup).unwrap();
        std::fs::create_dir_all(dir.join("examples")).unwrap();
        std::fs::write(
            dir.join("examples/fixtures.toml"),
            "[[workspace_fixture]]\nid = \"r\"\ndir = \"ws\"\nbringup = \"src/b\"\nimage = \"x\"\n\
             [[workspace_fixture]]\nid = \"e\"\ndir = \"ws\"\nbringup = \"src/b\"\nimage = \"x\"\n\
             env = { NROS_ENTRY_LOCATOR = \"tcp/h:12\" }\n",
        )
        .unwrap();
        std::fs::write(bringup.join("system.toml"), "[image.x]\nboard = \"b\"\n").unwrap();
        let none = baked_locator_in(dir, "r");
        let env = baked_locator_in(dir, "e");
        std::fs::write(
            bringup.join("system.toml"),
            "[image.x]\nboard = \"b\"\nlocator = \"tcp/h:34\"\n",
        )
        .unwrap();
        let stated = baked_locator_in(dir, "e");
        assert!(none.is_err(), "a row with no carrier resolved to {none:?}");
        assert_eq!(env.as_deref(), Ok("tcp/h:12"));
        assert_eq!(
            stated.as_deref(),
            Ok("tcp/h:34"),
            "the image's own locator comes first"
        );
    }
}
