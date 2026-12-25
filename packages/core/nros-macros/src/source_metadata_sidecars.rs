//! The `nros::main!` bake reads source-metadata sidecars.
//!
//! The CLI bake applies the `max(model_wiring, recorded)` rule. The macro
//! once stayed on the model bound, because a macro expansion had no
//! guarantee that anything had produced a sidecar; `nros sync` now refreshes
//! sidecars as its last step and stamps each with a content-addressed
//! provenance digest, so the macro can read them.
//!
//! The objection that DID rule out a naive approach still stands and is
//! respected here: nothing in this module shells out. Spawning a nested
//! `cargo build` during proc-macro expansion is the trap. Reading a JSON
//! file that a prior build step already wrote is not.
//!
//! Why the sidecar matters to the MACRO specifically: on boards that honor
//! per-entry sizing the macro's derived value IS the executor's capacity
//! (`Executor::open_sized`). A node with one modelled subscription and five
//! timers derives 3 slots from the model and dies at boot on the third timer —
//! the CLI's check cannot save it, because the CLI only refuses over-capacity
//! systems, it does not size this executor.
//!
//! No schema struct is mirrored here, and no counting rule either. The slot
//! accounting lives in `nros_orchestration_ir::sidecar_slots` — the same crate
//! that holds the merge rule — because the CLI bake reads these sidecars too
//! and the two must agree: the CLI REFUSES an over-capacity system while this
//! macro SIZES the executor, so a disagreement is an image that passes the
//! check and dies at boot anyway. This module owns discovery and file I/O only.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

/// `(package, executable)` → recorded callback slots.
pub type RecordedSlots = BTreeMap<(String, String), usize>;

/// What [`collect`] found: the counts, plus the files they came from.
///
/// The paths matter as much as the counts. The macro emits `include_bytes!`
/// rebuild stamps for every file that influenced its decision, and a sidecar
/// now does: edit a node's source, `nros sync` rewrites its sidecar, and the
/// Entry must re-expand or it keeps an executor sized for the old topology —
/// the museum-data failure in its most literal form.
#[derive(Debug, Default)]
pub struct Sidecars {
    pub slots: RecordedSlots,
    /// `(package, executable)` → the callback-group ids the node's code
    /// states, the Rust road's equivalent of the cmake `CALLBACK_GROUPS`
    /// keyword (`entry_groups::groups_of_component`).
    pub groups: BTreeMap<(String, String), Vec<String>>,
    pub paths: Vec<PathBuf>,
    // GitHub #7683.
    /// Sidecars whose launch variants could not all be read:
    /// the component's count would be one variant's, possibly below another
    /// image's, so the caller refuses rather than sizing from the copy.
    pub errors: Vec<String>,
}

/// Collect every sidecar reachable from an Entry package directory.
///
/// Walks up to the workspace root (the first ancestor with a `src/` directory
/// holding packages, else the ancestor holding the entry itself), then reads
/// `<pkg>/metadata/*.json` for each package. Absence is never an error: no
/// sidecars means the caller keeps the model bound, which is exactly the
/// pre-307 behaviour.
pub fn collect(entry_manifest_dir: &Path) -> Sidecars {
    let mut out = Sidecars::default();
    for pkg_dir in sibling_package_dirs(entry_manifest_dir) {
        let dir = pkg_dir.join("metadata");
        let Ok(files) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = files.flatten().map(|f| f.path()).collect();
        files.sort();
        for path in files {
            if path.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            let Some(value) = read_value(&path) else {
                continue;
            };
            // GitHub #7683 -- a component file that does not stand for every
            // launch variant is read as ALL of them, through the rule the CLI
            // bake reads them by; each folds below by its own per-kind rule.
            let docs =
                match nros_orchestration_ir::sidecar_variants::component_documents(&path, value) {
                    Ok(docs) => docs,
                    Err(why) => {
                        out.paths.push(path);
                        out.errors.push(why);
                        continue;
                    }
                };
            for (doc_path, value) in docs {
                fold(&mut out, &doc_path, &value);
            }
            out.paths.push(path);
        }
    }
    out.paths.sort();
    out.paths.dedup();
    out
}

/// Fold one sidecar document: its slots by max (the slots ONE image's node
/// consumes are one variant's, so the max over variants covers every image),
/// its groups by union.
fn fold(out: &mut Sidecars, path: &Path, value: &serde_json::Value) {
    if let Some((key, slots)) = nros_orchestration_ir::sidecar_slots::slots_of_component(value) {
        let cell = out.slots.entry(key).or_insert(0);
        *cell = (*cell).max(slots);
        out.paths.push(path.to_path_buf());
    }
    // Union across sidecars for one component, in first-seen order.
    if let Some((key, ids)) = nros_orchestration_ir::entry_groups::groups_of_component(value) {
        let cell = out.groups.entry(key).or_default();
        for id in ids {
            if !cell.contains(&id) {
                cell.push(id);
            }
        }
    }
}

/// The packages whose sidecars an entry reads: every package of its
/// workspace, at any depth, or for a standalone entry the directories beside
/// it. Only the workspace is walked deep; a standalone entry's parent may hold
/// anything.
fn sibling_package_dirs(entry_manifest_dir: &Path) -> Vec<PathBuf> {
    if let Ok(ws) = nros_orchestration_ir::model_location::workspace_root(entry_manifest_dir) {
        return nros_pkg_index::package_dirs(&ws.join("src")).dirs;
    }
    // GitHub #6966 -- an entry `nros configure` generates lives under the
    // workspace's build directory, not under its `src/`, so the bringup rule
    // above does not place it. The walk the macro builds its package index
    // with does (`NROS_WORKSPACE_ROOT`, then the workspace marker). Its later
    // passes can answer the entry's own cargo workspace or the checkout, so the
    // answer counts only when its `src/` holds packages.
    if let Ok(ws) = nros_pkg_index::detect_workspace_root(entry_manifest_dir)
        && nros_pkg_index::src_holds_package(&ws.join("src"))
    {
        return nros_pkg_index::package_dirs(&ws.join("src")).dirs;
    }
    let mut dirs: Vec<PathBuf> = entry_manifest_dir
        .parent()
        .and_then(|p| std::fs::read_dir(p).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    dirs.sort();
    dirs
}

/// Read one sidecar as JSON; the shared rules do the rest.
fn read_value(path: &Path) -> Option<serde_json::Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&raw).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(tag: &str) -> crate::test_scratch::Scratch {
        let dir = crate::test_scratch::Scratch::new(&format!("sidecars-{tag}"));
        std::fs::create_dir_all(dir.join("src/talker_pkg/metadata")).unwrap();
        std::fs::create_dir_all(dir.join("src/linux_entry/src")).unwrap();
        std::fs::write(dir.join("src/talker_pkg/package.xml"), "<package/>").unwrap();
        std::fs::write(dir.join("src/linux_entry/package.xml"), "<package/>").unwrap();
        dir
    }

    fn sidecar(pkg: &str, exec: &str, subs: usize, timers: usize) -> String {
        let arr = |n: usize| vec!["{}"; n].join(",");
        format!(
            r#"{{"package":"{pkg}","executable":"{exec}","nodes":[{{"subscribers":[{}],
               "timers":[{}],"services":[],"actions":[],"publishers":[{{}},{{}}]}}]}}"#,
            arr(subs),
            arr(timers)
        )
    }

    /// The shape that motivates the whole phase: one subscription the model can
    /// see, plus timers it cannot.
    #[test]
    fn counts_subs_and_timers_but_not_publishers() {
        let dir = ws("counts");
        std::fs::write(
            dir.join("src/talker_pkg/metadata/talker.json"),
            sidecar("talker_pkg", "talker", 1, 5),
        )
        .unwrap();
        let found = collect(&dir.join("src/linux_entry"));
        assert_eq!(found.paths.len(), 1, "the sidecar is tracked for rebuilds");
        assert_eq!(
            found
                .slots
                .get(&("talker_pkg".into(), "talker".into()))
                .copied(),
            Some(6),
            "1 sub + 5 timers = 6 slots; the 2 publishers take none"
        );
    }

    /// GitHub #7683 -- a component whose launch variants differ in structure
    /// (A: more timers, B: more subscriptions, each a callback group of its
    /// own) and whose component file copies A without dominating: the entry
    /// is sized from the variant needing the most slots, and sees both
    /// groups, never the copy alone. A listed variant that is missing is an
    /// error, never the copy.
    #[test]
    fn a_split_component_is_sized_from_every_launch_variant() {
        let dir = ws("variants");
        let md = dir.join("src/talker_pkg/metadata");
        let with_group = |body: String, group: &str| {
            let mut v: serde_json::Value = serde_json::from_str(&body).unwrap();
            v["callbacks"] = serde_json::json!([{"id": "cb", "group": group}]);
            v
        };
        let a = with_group(sidecar("talker_pkg", "talker", 1, 5), "a_group");
        let b = with_group(sidecar("talker_pkg", "talker", 7, 0), "b_group");
        let mut top = a.clone();
        top["variants"] = serde_json::json!({"ids": ["aaaaaaaaaaaa", "bbbbbbbbbbbb"], "copy_of": "aaaaaaaaaaaa", "dominates": false});
        std::fs::write(md.join("talker.json"), top.to_string()).unwrap();
        std::fs::create_dir_all(md.join("talker.variants")).unwrap();
        std::fs::write(md.join("talker.variants/aaaaaaaaaaaa.json"), a.to_string()).unwrap();
        let found = collect(&dir.join("src/linux_entry"));
        assert!(
            found.errors.iter().any(|e| e.contains("bbbbbbbbbbbb")),
            "a missing variant is refused: {:?}",
            found.errors
        );

        std::fs::write(md.join("talker.variants/bbbbbbbbbbbb.json"), b.to_string()).unwrap();
        let found = collect(&dir.join("src/linux_entry"));
        assert!(found.errors.is_empty(), "{:?}", found.errors);
        let key = ("talker_pkg".to_string(), "talker".to_string());
        assert_eq!(
            found.slots.get(&key).copied(),
            Some(7),
            "B needs 7 slots; the copy (A) states 6"
        );
        assert_eq!(found.groups[&key], ["a_group", "b_group"]);
        assert!(
            found
                .paths
                .contains(&md.join("talker.variants/bbbbbbbbbbbb.json"))
        );
    }

    /// #6333 -- a package in a group folder is a package of the workspace, so
    /// its slots size the entry too, and a grouped entry finds its siblings.
    #[test]
    fn a_grouped_package_and_a_grouped_entry_find_each_other() {
        let dir = ws("grouped");
        let grouped = dir.join("src/grp/sub/radar_pkg");
        std::fs::create_dir_all(grouped.join("metadata")).unwrap();
        std::fs::write(grouped.join("package.xml"), "<package/>").unwrap();
        std::fs::write(
            grouped.join("metadata/radar.json"),
            sidecar("radar_pkg", "radar", 2, 1),
        )
        .unwrap();
        let entry = dir.join("src/apps/board_entry");
        std::fs::create_dir_all(&entry).unwrap();
        for from in [dir.join("src/linux_entry"), entry] {
            let found = collect(&from);
            assert_eq!(
                found.slots.get(&("radar_pkg".into(), "radar".into())),
                Some(&3),
                "from {}",
                from.display()
            );
        }
    }

    // GitHub #6966.
    /// An entry generated under the workspace's build directory reads the
    /// workspace's packages, so the groups and slots its nodes' code states
    /// reach it.
    #[test]
    fn an_entry_generated_under_the_build_directory_reads_the_workspace() {
        let dir = ws("generated");
        std::fs::write(dir.join(nros_pkg_index::COLCON_WORKSPACE_MARKER), "").unwrap();
        std::fs::write(
            dir.join("src/talker_pkg/metadata/talker.json"),
            sidecar("talker_pkg", "talker", 1, 1),
        )
        .unwrap();
        let entry = dir.join("build/bare-metal-zenoh/board_entry");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(
            entry.join("Cargo.toml"),
            "[package]\nname = \"board_entry\"\n[workspace]\n",
        )
        .unwrap();
        let found = collect(&entry);
        assert_eq!(
            found.slots.get(&("talker_pkg".into(), "talker".into())),
            Some(&2),
            "{:?}",
            found.paths
        );
    }

    /// issue 2432 — the groups the node's code states reach the macro.
    #[test]
    fn records_the_callback_groups_the_code_states() {
        let dir = ws("groups");
        std::fs::write(
            dir.join("src/talker_pkg/metadata/talker.json"),
            r#"{"package":"talker_pkg","executable":"talker","nodes":[],
               "callbacks":[{"id":"on_tick","group":"ctrl"},{"id":"x","group":null}]}"#,
        )
        .unwrap();
        let found = collect(&dir.join("src/linux_entry"));
        assert_eq!(
            found.groups.get(&("talker_pkg".into(), "talker".into())),
            Some(&vec!["ctrl".to_string()])
        );
    }

    /// A workspace with no sidecars must yield nothing rather than failing —
    /// the caller falls back to the model bound (pre-307 behaviour).
    #[test]
    fn absent_sidecars_are_not_an_error() {
        let dir = ws("absent");
        assert!(collect(&dir.join("src/linux_entry")).slots.is_empty());
    }

    /// Malformed JSON is skipped, not fatal: a bake that died because a stale
    /// sidecar existed would be worse than the bug this phase fixes.
    #[test]
    fn garbage_sidecar_is_skipped() {
        let dir = ws("garbage");
        std::fs::write(dir.join("src/talker_pkg/metadata/talker.json"), "not json").unwrap();
        let found = collect(&dir.join("src/linux_entry"));
        assert!(found.slots.is_empty() && found.paths.is_empty());
    }

    /// An entry's own `src/` (Rust sources, no `package.xml`) must not be
    /// mistaken for the workspace's package root.
    #[test]
    fn entrys_own_src_dir_is_not_the_workspace_root() {
        let dir = ws("own_src");
        std::fs::write(
            dir.join("src/talker_pkg/metadata/talker.json"),
            sidecar("talker_pkg", "talker", 2, 0),
        )
        .unwrap();
        // Walk starts inside `<ws>/src/linux_entry`, which HAS a `src/`.
        let found = collect(&dir.join("src/linux_entry"));
        assert_eq!(
            found.slots.len(),
            1,
            "resolved to <ws>/src, not <entry>/src"
        );
    }
}
