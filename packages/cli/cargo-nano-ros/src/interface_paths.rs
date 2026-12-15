//! The one ordered list of places an interface package is looked for.
//!
//! Every build road reads packages through this list, in this order, and the
//! first entry that has a package decides:
//!
//! 1. the workspace's source roots (`src/`, then its `package_paths`);
//! 2. its underlays: the exported `NROS_INTERFACE_SEARCH_PATH`;
//! 3. `AMENT_PREFIX_PATH`, in order;
//! 4. the interface packages nano-ros bundles.
//!
//! An entry is searched at any depth ([`nros_pkg_index::package_dirs`]); an
//! ament prefix holds its packages at `share/<pkg>`.
// RFC-0152 D2, GitHub #6333.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde::Serialize;

/// Why an entry is on the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Origin {
    /// The workspace's own source directory, or the package configured.
    Workspace,
    /// `[workspace] package_paths` in the workspace's `nros.toml`.
    PackagePaths,
    /// A `--base-paths` root.
    BasePaths,
    /// An interface package beside the package configured on its own.
    Beside,
    /// An entry of `NROS_INTERFACE_SEARCH_PATH`.
    SearchPath,
    /// An entry of `AMENT_PREFIX_PATH`.
    Ament,
    /// The interface packages bundled with nano-ros.
    Bundled,
}

impl Origin {
    /// The reason, as `nros ws interface-paths` prints it.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Origin::Workspace => "the workspace's own packages",
            Origin::PackagePaths => "package_paths in nros.toml",
            Origin::BasePaths => "--base-paths",
            Origin::Beside => "an interface package beside this one",
            Origin::SearchPath => "NROS_INTERFACE_SEARCH_PATH",
            Origin::Ament => "AMENT_PREFIX_PATH",
            Origin::Bundled => "bundled with nano-ros, used last",
        }
    }
}

/// One entry of the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InterfacePath {
    /// The directory searched. For an ament prefix, its `share`.
    pub dir: PathBuf,
    pub origin: Origin,
}

/// THE list: `roots` (the workspace's, already in order), then each entry of
/// `exported` not already there, then the ament prefixes of `ament`, then the
/// bundled packages. An entry naming the bundled directory is dropped from the
/// first two: naming it is how a build opts in to the bundled copies, and it
/// stays last, or it would shadow ament.
#[must_use]
pub fn interface_paths(
    roots: Vec<InterfacePath>,
    exported: Option<&str>,
    ament: Option<&str>,
) -> Vec<InterfacePath> {
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let bundled = crate::bundled_interfaces_dir();
    let bundled_canon = bundled.as_deref().map(canon);
    let mut out: Vec<InterfacePath> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    let exported = exported
        .unwrap_or_default()
        .split([':', ';'])
        .filter(|s| !s.is_empty())
        .map(|s| InterfacePath {
            dir: PathBuf::from(s),
            origin: Origin::SearchPath,
        });
    for entry in roots.into_iter().chain(exported) {
        let c = canon(&entry.dir);
        if Some(&c) != bundled_canon.as_ref() && !seen.contains(&c) {
            seen.push(c);
            out.push(entry);
        }
    }
    let separator = if cfg!(windows) { ';' } else { ':' };
    for prefix in ament
        .unwrap_or_default()
        .split(separator)
        .filter(|s| !s.is_empty())
    {
        let dir = Path::new(prefix).join("share");
        let c = canon(&dir);
        if !seen.contains(&c) {
            seen.push(c);
            out.push(InterfacePath {
                dir,
                origin: Origin::Ament,
            });
        }
    }
    out.extend(bundled.map(|dir| InterfacePath {
        dir,
        origin: Origin::Bundled,
    }));
    out
}

/// [`interface_paths`] as this process's environment states it, behind a
/// search path already joined: what a codegen subprocess runs with.
#[must_use]
pub fn interface_paths_of(search_path: Option<&str>) -> Vec<InterfacePath> {
    // search-path-edge: the ament half of the list, read where it is composed.
    let ament = std::env::var("AMENT_PREFIX_PATH").ok();
    interface_paths(Vec::new(), search_path, ament.as_deref())
}

/// A package the list resolves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub dir: PathBuf,
    pub origin: Origin,
    /// Every directory of the deciding entry that holds this name, when there
    /// is more than one; a reader that needs the package refuses.
    pub copies: Vec<PathBuf>,
}

/// Every package the list reaches, by name, the first entry that has it
/// deciding. Names and places only: no interface is read, so this is cheap
/// enough to ask at every configure.
#[must_use]
pub fn packages(paths: &[InterfacePath]) -> BTreeMap<String, Located> {
    let mut out: BTreeMap<String, Located> = BTreeMap::new();
    for entry in paths {
        let mut here: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
        for (name, dir) in packages_in(entry) {
            here.entry(name).or_default().push(dir);
        }
        for (name, dirs) in here {
            out.entry(name).or_insert_with(|| Located {
                dir: dirs[0].clone(),
                origin: entry.origin,
                copies: if dirs.len() > 1 { dirs } else { Vec::new() },
            });
        }
    }
    out
}

fn packages_in(entry: &InterfacePath) -> Vec<(String, PathBuf)> {
    if !matches!(entry.origin, Origin::Ament | Origin::Bundled) {
        return nros_pkg_index::package_dirs(&entry.dir)
            .dirs
            .into_iter()
            .filter_map(|d| {
                let name = nros_pkg_index::read_package_xml_name(&d.join("package.xml")).ok()?;
                Some((name, d))
            })
            .collect();
    }
    // Installed: flat, named by the directory, and an install may have
    // stripped the `package.xml`.
    let mut found: Vec<(String, PathBuf)> = std::fs::read_dir(&entry.dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|d| {
            d.join("package.xml").is_file()
                || ["msg", "srv", "action"].iter().any(|k| d.join(k).is_dir())
        })
        .filter_map(|d| Some((d.file_name()?.to_str()?.to_string(), d)))
        .collect();
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir.join("msg")).unwrap();
        std::fs::write(dir.join("msg/A.msg"), "int32 x\n").unwrap();
        std::fs::write(
            dir.join("package.xml"),
            format!("<package format=\"3\"><name>{name}</name><version>0.1.0</version></package>"),
        )
        .unwrap();
    }

    fn root(dir: PathBuf, origin: Origin) -> InterfacePath {
        InterfacePath { dir, origin }
    }

    #[test]
    fn the_first_entry_that_has_a_package_decides() {
        let t = tempfile::tempdir().unwrap();
        let (ws, under, ament) = (
            t.path().join("ws/src"),
            t.path().join("under"),
            t.path().join("ament"),
        );
        pkg(&ws.join("group/my_dir"), "my_msgs");
        pkg(&under.join("deep/er/my_msgs"), "my_msgs");
        pkg(&under.join("deep/er/under_msgs"), "under_msgs");
        pkg(&ament.join("share/my_msgs"), "my_msgs");
        pkg(&ament.join("share/under_msgs"), "under_msgs");
        pkg(&ament.join("share/ros_msgs"), "ros_msgs");
        let paths = interface_paths(
            vec![root(ws.clone(), Origin::Workspace)],
            under.to_str(),
            ament.to_str(),
        );
        let origins: Vec<Origin> = paths.iter().map(|p| p.origin).collect();
        assert_eq!(
            &origins[..3],
            [Origin::Workspace, Origin::SearchPath, Origin::Ament]
        );
        let found = packages(&paths);
        // By the name it declares, whatever its directory is called.
        assert_eq!(found["my_msgs"].dir, ws.join("group/my_dir"));
        assert_eq!(found["under_msgs"].origin, Origin::SearchPath);
        assert_eq!(found["ros_msgs"].origin, Origin::Ament);
    }

    /// One name twice in the entry that decides it is marked; the same two
    /// copies in a later entry, which decides nothing, are not.
    #[test]
    fn a_name_twice_in_the_deciding_entry_keeps_every_copy() {
        let t = tempfile::tempdir().unwrap();
        let (ws, under) = (t.path().join("src"), t.path().join("under"));
        pkg(&ws.join("a/x_bringup"), "x_bringup");
        pkg(&ws.join("b/x_bringup"), "x_bringup");
        pkg(&ws.join("my_msgs"), "my_msgs");
        pkg(&under.join("a/my_msgs"), "my_msgs");
        pkg(&under.join("b/my_msgs"), "my_msgs");
        let found = packages(&interface_paths(
            vec![root(ws.clone(), Origin::Workspace)],
            under.to_str(),
            None,
        ));
        assert_eq!(
            found["x_bringup"].copies,
            [ws.join("a/x_bringup"), ws.join("b/x_bringup")]
        );
        assert!(found["my_msgs"].copies.is_empty());
    }

    /// Ruling Q3: an ignore marker means the same in an underlay.
    #[test]
    fn an_ignored_package_in_an_underlay_is_passed_over() {
        let t = tempfile::tempdir().unwrap();
        let (under, ament) = (t.path().join("under"), t.path().join("ament"));
        for (i, marker) in ["COLCON_IGNORE", "AMENT_IGNORE"].iter().enumerate() {
            let name = format!("p{i}_msgs");
            pkg(&under.join(&name), &name);
            std::fs::write(under.join(&name).join(marker), "").unwrap();
            pkg(&ament.join("share").join(&name), &name);
        }
        let found = packages(&interface_paths(vec![], under.to_str(), ament.to_str()));
        assert_eq!(found["p0_msgs"].origin, Origin::Ament);
        assert_eq!(found["p1_msgs"].origin, Origin::Ament);
    }

    #[test]
    fn an_entry_named_twice_is_listed_once_where_it_first_stands() {
        let t = tempfile::tempdir().unwrap();
        let ws = t.path().join("src");
        std::fs::create_dir_all(&ws).unwrap();
        let exported = format!("{0}:{0}", ws.display());
        let paths = interface_paths(
            vec![root(ws.clone(), Origin::Workspace)],
            Some(&exported),
            None,
        );
        let here: Vec<_> = paths.iter().filter(|p| p.dir == ws).collect();
        assert_eq!(here.len(), 1);
        assert_eq!(here[0].origin, Origin::Workspace);
    }

    /// Naming the bundled directory opts in to its copies; it must not move
    /// them ahead of ament.
    #[test]
    fn the_bundled_directory_stays_last_when_it_is_named() {
        let Some(bundled) = crate::bundled_interfaces_dir() else {
            panic!("this checkout bundles interface packages");
        };
        let paths = interface_paths(vec![], bundled.to_str(), Some("/nowhere"));
        assert_eq!(
            paths.iter().map(|p| p.origin).collect::<Vec<_>>(),
            [Origin::Ament, Origin::Bundled]
        );
    }
}
