//! The interface types a workspace reaches, one reader for `nros interface`
//! and for the completion cache (phase-569 W4d, RFC-0133 D7).
//!
//! The search path is the one codegen resolves through
//! (`cargo_nano_ros::load_index_with_fallback`): `NROS_INTERFACE_SEARCH_PATH`,
//! then the ament environment, then the bundled interfaces. The workspace's
//! own `src/` (and its root, for a single-package leaf) is searched first, so
//! a type the user is editing shadows an installed one of the same name, as it
//! does in a build.
//!
//! It lives outside `cmd::interface` because `nros configure` writes the type
//! names into the completion cache, and reaching a leaf verb from configure
//! would put that verb in the code every build runs.

use std::path::Path;

use eyre::{Result, WrapErr};
use rosidl_bindgen::ament::AmentIndex;

/// The interface index for `workspace` (default: the current directory).
pub fn load(workspace: Option<&Path>) -> Result<AmentIndex> {
    let ws = match workspace {
        Some(w) => w.to_path_buf(),
        None => std::env::current_dir().wrap_err("resolving cwd")?,
    };
    let mut index = AmentIndex::from_path_string("")?;
    // The entries a build's search path names, so `nros interface` sees what
    // a build sees. A directory that is neither a workspace nor a package has
    // none, and lists what the environment reaches.
    let dirs = crate::cmd::ws::interface_search_roots(&ws, &[]).unwrap_or_default();
    for dir in &dirs {
        if dir.is_dir()
            && let Ok(local) = AmentIndex::from_directory(dir)
        {
            index.merge(local);
        }
    }
    index.merge(cargo_nano_ros::load_index_with_fallback(false)?);
    Ok(index)
}

/// Every type `index` reaches, as `<package>/<msg|srv|action>/<Name>`,
/// sorted and without repeats.
pub fn type_names(index: &AmentIndex) -> Vec<String> {
    let mut out = std::collections::BTreeSet::new();
    for p in index.packages().values() {
        for (kind, names) in [
            ("msg", p.message_names()),
            ("srv", p.service_names()),
            ("action", p.action_names()),
        ] {
            for n in names {
                out.insert(format!("{}/{kind}/{n}", p.name));
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn type_names_lists_every_kind_once() {
        let dir = tempfile::tempdir().unwrap();
        for (rel, body) in [
            ("a/msg/Inner.msg", "int32 x\n"),
            ("a/srv/Ask.srv", "---\nbool r\n"),
            ("b/action/Go.action", "int32 g\n---\n---\n"),
        ] {
            let p = dir.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        let index = AmentIndex::from_directory(dir.path()).unwrap();
        assert_eq!(
            type_names(&index),
            ["a/msg/Inner", "a/srv/Ask", "b/action/Go"]
        );
    }
    /// A workspace whose interface packages are reached only through
    /// `nros.toml [workspace] package_paths`, with no `src/`: the verbs see
    /// what `nros configure` and `nros build` find there.
    #[test]
    fn package_paths_reach_the_interface_verbs_without_a_src_dir() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("nros.toml"),
            "[workspace]\npackage_paths = [\"msgs\"]\n",
        )
        .unwrap();
        let pkg = ws.path().join("msgs/my_msgs");
        crate::cmd::ws::interface_search_roots_test_pkg(&pkg, "my_msgs", true);
        std::fs::create_dir_all(pkg.join("msg")).unwrap();
        std::fs::write(pkg.join("msg/Ping.msg"), "int32 seq\n").unwrap();
        assert!(!ws.path().join("src").exists());

        let index = load(Some(ws.path())).unwrap();
        assert!(
            type_names(&index).contains(&"my_msgs/msg/Ping".to_string()),
            "{:?}",
            type_names(&index)
                .iter()
                .filter(|t| t.starts_with("my_"))
                .collect::<Vec<_>>()
        );
    }

    /// An out-of-workspace `package_paths` root holding vcs-cloned message
    /// packages (each with its own `.git`): a package under any ignore marker,
    /// on itself or on a directory above it, is not listed, while its
    /// unmarked siblings are.
    #[test]
    fn ignored_packages_under_a_package_paths_root_are_not_listed() {
        let ws = tempfile::tempdir().unwrap();
        std::fs::write(
            ws.path().join("nros.toml"),
            "[workspace]\npackage_paths = [\"external\"]\n",
        )
        .unwrap();
        let msgs = |pkg: &Path, name: &str, marker: Option<&str>| {
            crate::cmd::ws::interface_search_roots_test_pkg(pkg, name, true);
            std::fs::create_dir_all(pkg.join("msg")).unwrap();
            std::fs::write(pkg.join("msg/Ping.msg"), "int32 seq\n").unwrap();
            std::fs::create_dir_all(pkg.join(".git")).unwrap();
            if let Some(m) = marker {
                std::fs::write(pkg.join(m), "").unwrap();
            }
        };
        let clone = ws.path().join("external/tier4_autoware_msgs");
        std::fs::create_dir_all(clone.join(".git")).unwrap();
        msgs(
            &clone.join("tier4_v2x_msgs"),
            "tier4_v2x_msgs",
            Some("COLCON_IGNORE"),
        );
        msgs(
            &clone.join("tier4_hmi_msgs"),
            "tier4_hmi_msgs",
            Some(".nros-ignore"),
        );
        msgs(
            &clone.join("tier4_planning_msgs"),
            "tier4_planning_msgs",
            None,
        );
        // A marker on a parent prunes every package below it.
        let parked = ws.path().join("external/parked");
        std::fs::create_dir_all(&parked).unwrap();
        std::fs::write(parked.join("AMENT_IGNORE"), "").unwrap();
        msgs(&parked.join("tier4_debug_msgs"), "tier4_debug_msgs", None);

        let index = load(Some(ws.path())).unwrap();
        let mut tier4: Vec<&str> = index
            .packages()
            .keys()
            .map(String::as_str)
            .filter(|n| n.starts_with("tier4_"))
            .collect();
        tier4.sort_unstable();
        assert_eq!(tier4, ["tier4_planning_msgs"]);
    }
}
